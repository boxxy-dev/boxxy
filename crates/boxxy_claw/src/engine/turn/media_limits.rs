//! Self-healing multimodal image & payload-size limit classifier, session budget tracker,
//! and oldest-first media trimmer for automatic single-retry recovery.

use crate::engine::session::SessionState;
use rig::message::{DocumentSourceKind, Image, Message, ToolResultContent, UserContent};
use std::sync::Arc;
use tokio::sync::Mutex;

pub const OMITTED_HISTORY_TOOL_IMAGE_NOTE: &str =
    "[Older tool image omitted to stay within provider media limit]";
pub const OMITTED_PROMPT_IMAGE_NOTE: &str =
    "[Earlier attached image omitted to stay within provider media limit]";
pub const OMITTED_OVERSIZE_PROMPT_IMAGE_NOTE: &str =
    "[Attached image omitted to stay within provider payload limit]";

/// Per-session learned media budget persisted in [`SessionState`] until exchange-boundary
/// compaction shrinks history or the active model changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionMediaBudget {
    /// Maximum number of images allowed in a single completion request.
    pub max_images: Option<usize>,
    /// Maximum combined base64/raw media bytes allowed in a single completion request.
    pub max_media_bytes: Option<usize>,
}

impl SessionMediaBudget {
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.max_images.is_some() || self.max_media_bytes.is_some()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[must_use]
    fn merge_tighter(self, other: Self) -> Self {
        let max_images = match (self.max_images, other.max_images) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let max_media_bytes = match (self.max_media_bytes, other.max_media_bytes) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        Self {
            max_images,
            max_media_bytes,
        }
    }
}

/// Recoverable provider error class caused by excess image count or request payload size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaOrPayloadFailure {
    ImageCountExceeded { max: Option<usize> },
    PayloadTooLarge,
}

/// Applies ~25% safety headroom (`floor(trigger * 0.75).max(1)`) to an observed failure threshold.
#[must_use]
pub const fn apply_headroom_25(trigger: usize) -> usize {
    let scaled = trigger.saturating_mul(3) / 4;
    if scaled == 0 { 1 } else { scaled }
}

fn parse_clean_usize_token(tok: &str) -> Option<usize> {
    let trimmed = tok.trim_matches(|c: char| !c.is_ascii_digit());
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<usize>().ok().filter(|&n| n <= 1_024)
}

fn is_image_noun(tok: &str) -> bool {
    let alpha: String = tok.chars().filter(char::is_ascii_alphabetic).collect();
    matches!(
        alpha.as_str(),
        "image" | "images" | "img" | "imgs" | "picture" | "pictures"
    )
}

/// Extracts an explicit integer image limit `N` from normalized lowercase error text
/// (e.g. `"at most 5 image(s)"`, `"maximum of 10 images"`, `"max 2 images"`, `"more than 4 images"`).
#[must_use]
fn extract_image_count_limit(lower: &str) -> Option<usize> {
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    for (idx, &tok) in tokens.iter().enumerate() {
        if !is_image_noun(tok) || idx == 0 {
            continue;
        }

        // Look at `<num> image(s)` preceded by a limit qualifier within 1..=3 words.
        if let Some(n) = parse_clean_usize_token(tokens[idx - 1]) {
            let start = idx.saturating_sub(4);
            let prefix = tokens[start..idx - 1].join(" ");
            let clean_prefix: String = prefix
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
                .collect();
            let p_words: Vec<&str> = clean_prefix.split_whitespace().collect();
            let has_qualifier = p_words.iter().any(|&w| {
                matches!(
                    w,
                    "most"
                        | "max"
                        | "maximum"
                        | "limit"
                        | "only"
                        | "exceed"
                        | "exceeds"
                        | "exceeded"
                )
            }) || p_words
                .windows(2)
                .any(|w| matches!(w, ["up", "to"] | ["more", "than"]));
            if has_qualifier {
                return Some(n);
            }
        }
    }
    None
}

/// Pure classifier inspecting a provider error message or response body for image-count
/// or request-payload-size rejections.
#[must_use]
pub fn classify_media_or_payload_error(err_text: &str) -> Option<MediaOrPayloadFailure> {
    let trimmed = err_text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();

    // Never confuse token context-window overflows with multimodal byte/image caps unless
    // an explicit HTTP 413 or `too_many_images` phrase is present.
    let is_token_context_overflow = lower.contains("context_length_exceeded")
        || lower.contains("maximum context length")
        || lower.contains("prompt is too long");

    if let Some(max) = extract_image_count_limit(&lower) {
        return Some(MediaOrPayloadFailure::ImageCountExceeded { max: Some(max) });
    }

    if lower.contains("too_many_images")
        || lower.contains("too many images")
        || lower.contains("too many image inputs")
        || lower.contains("exceeds the maximum number of images")
        || lower.contains("exceeded maximum images")
        || lower.contains("image limit exceeded")
    {
        return Some(MediaOrPayloadFailure::ImageCountExceeded { max: None });
    }

    if lower.contains("413 payload too large")
        || lower.contains("413 request entity too large")
        || lower.contains("http 413")
        || lower.contains("status 413")
        || lower.contains("status: 413")
        || lower.contains("\"code\":413")
        || lower.contains("\"code\": 413")
        || lower.contains("request entity too large")
        || lower.contains("payload too large")
        || lower.contains("payload_too_large")
        || lower.contains("request_too_large")
        || lower.contains("request too large")
        || lower.contains("entity too large")
        || lower.contains("body too large")
        || lower.contains("maximum request size")
        || lower.contains("image_too_large")
        || lower.contains("image is too large")
        || lower.contains("user_request_timeout")
        || lower.contains("408 request timeout")
        || (!is_token_context_overflow && lower.contains("string too long"))
    {
        return Some(MediaOrPayloadFailure::PayloadTooLarge);
    }

    None
}

/// Classifies a structured [`rig::completion::PromptError`] for recoverable media/payload limits.
///
/// Inspects HTTP status codes, provider error codes, and raw response bodies on
/// [`rig::error::ErrorReport`] before falling back to formatted error strings.
#[must_use]
pub fn classify_prompt_error(err: &rig::completion::PromptError) -> Option<MediaOrPayloadFailure> {
    let report_opt: Option<std::borrow::Cow<'_, rig::error::ErrorReport>> = match err {
        rig::completion::PromptError::Provider(p) => Some(std::borrow::Cow::Owned(p.report())),
        rig::completion::PromptError::Report(r) => Some(std::borrow::Cow::Borrowed(r)),
        _ => None,
    };

    if let Some(report) = report_opt {
        if let Some(code) = report.code.as_deref()
            && let Some(hit) = classify_media_or_payload_error(code)
        {
            return Some(hit);
        }
        if let Some(hit) = classify_media_or_payload_error(&report.message) {
            return Some(hit);
        }
        if let Some(body) = report.provider_response_body()
            && let Some(hit) = classify_media_or_payload_error(body)
        {
            return Some(hit);
        }
        if matches!(report.http_status, Some(413 | 408)) {
            return Some(MediaOrPayloadFailure::PayloadTooLarge);
        }
        if report.is_context_overflow() {
            return None;
        }
    }

    classify_media_or_payload_error(&err.to_string())
}

fn image_payload_bytes(img: &Image) -> usize {
    match &img.data {
        DocumentSourceKind::Base64(b64) => b64.len().max(1),
        DocumentSourceKind::Raw(bytes) => bytes.len().max(1),
        DocumentSourceKind::Url(url) => url.len().max(1),
        _ => 1,
    }
}

fn measure_message_media(msg: &Message) -> (usize, usize) {
    let Message::User { content } = msg else {
        return (0, 0);
    };
    let mut count = 0usize;
    let mut bytes = 0usize;
    for item in content {
        match item {
            UserContent::Image(img) => {
                count += 1;
                bytes = bytes.saturating_add(image_payload_bytes(img));
            }
            UserContent::ToolResult(tr) => {
                for tc in &tr.content {
                    if let ToolResultContent::Image(img) = tc {
                        count += 1;
                        bytes = bytes.saturating_add(image_payload_bytes(img));
                    }
                }
            }
            _ => {}
        }
    }
    (count, bytes)
}

/// Counts total images and total encoded media bytes across `(history, prompt)`.
#[must_use]
pub fn measure_turn_media(history: &[Message], prompt: &Message) -> (usize, usize) {
    let mut total_count = 0usize;
    let mut total_bytes = 0usize;
    for msg in history {
        let (c, b) = measure_message_media(msg);
        total_count = total_count.saturating_add(c);
        total_bytes = total_bytes.saturating_add(b);
    }
    let (pc, pb) = measure_message_media(prompt);
    (
        total_count.saturating_add(pc),
        total_bytes.saturating_add(pb),
    )
}

const fn is_over_budget(rem_images: usize, rem_bytes: usize, budget: SessionMediaBudget) -> bool {
    if let Some(max_imgs) = budget.max_images
        && rem_images > max_imgs
    {
        return true;
    }
    if let Some(max_bytes) = budget.max_media_bytes
        && rem_bytes > max_bytes
    {
        return true;
    }
    false
}

fn coalesce_adjacent_user_text(msg: &mut Message) {
    let Message::User { content } = msg else {
        return;
    };
    if content.len() <= 1 {
        return;
    }
    let mut merged: Vec<UserContent> = Vec::with_capacity(content.len());
    for part in std::mem::take(content) {
        match (merged.last_mut(), part) {
            (Some(UserContent::Text(prev)), UserContent::Text(curr)) => {
                if !prev.text.is_empty()
                    && !curr.text.is_empty()
                    && !prev.text.ends_with(char::is_whitespace)
                    && !curr.text.starts_with(char::is_whitespace)
                {
                    prev.text.push(' ');
                }
                prev.text.push_str(&curr.text);
            }
            (_, other) => merged.push(other),
        }
    }
    *content = merged;
}

fn strip_history_images_in_place(
    history: &mut [Message],
    rem_images: &mut usize,
    rem_bytes: &mut usize,
    budget: SessionMediaBudget,
) -> usize {
    let mut trimmed = 0usize;
    for msg in history.iter_mut() {
        if !is_over_budget(*rem_images, *rem_bytes, budget) {
            break;
        }
        let Message::User { content } = msg else {
            continue;
        };
        let mut touched_user_text = false;
        for part in content.iter_mut() {
            if !is_over_budget(*rem_images, *rem_bytes, budget) {
                break;
            }
            match part {
                UserContent::ToolResult(tr) => {
                    for tc in &mut tr.content {
                        if !is_over_budget(*rem_images, *rem_bytes, budget) {
                            break;
                        }
                        if let ToolResultContent::Image(img) = tc {
                            let sz = image_payload_bytes(img);
                            *tc = ToolResultContent::text(OMITTED_HISTORY_TOOL_IMAGE_NOTE);
                            *rem_images = rem_images.saturating_sub(1);
                            *rem_bytes = rem_bytes.saturating_sub(sz);
                            trimmed += 1;
                        }
                    }
                }
                UserContent::Image(img) => {
                    let sz = image_payload_bytes(img);
                    *part = UserContent::text(OMITTED_HISTORY_TOOL_IMAGE_NOTE);
                    *rem_images = rem_images.saturating_sub(1);
                    *rem_bytes = rem_bytes.saturating_sub(sz);
                    trimmed += 1;
                    touched_user_text = true;
                }
                _ => {}
            }
        }
        if touched_user_text {
            coalesce_adjacent_user_text(msg);
        }
    }
    trimmed
}

/// Trims excess images from `(history, prompt)` to satisfy `budget`, returning the number of
/// stripped images.
///
/// Projection order:
/// 1. Strips the **oldest** `ToolResultContent::Image` (and any `UserContent::Image`) blocks in
///    `history` first, preserving every `ToolResult` wrapper and `call_id`.
/// 2. Only when `history` has zero remaining images and `prompt` still exceeds `budget`, trims
///    excess oldest images from `prompt` (keeping at least the newest image in `prompt` unless
///    `allow_zero_prompt_images` is `true` or `budget.max_images == Some(0)`).
pub fn enforce_media_budget(
    history: &mut [Message],
    prompt: &mut Message,
    budget: SessionMediaBudget,
    allow_zero_prompt_images: bool,
) -> usize {
    if !budget.is_active() {
        return 0;
    }

    let (mut rem_images, mut rem_bytes) = measure_turn_media(history, prompt);
    if !is_over_budget(rem_images, rem_bytes, budget) {
        return 0;
    }

    let mut trimmed =
        strip_history_images_in_place(history, &mut rem_images, &mut rem_bytes, budget);
    if !is_over_budget(rem_images, rem_bytes, budget) {
        return trimmed;
    }

    // Pass 2: `history` now has zero remaining images; trim oldest images in `prompt` if still over budget.
    let (mut rem_prompt_images, _) = measure_message_media(prompt);
    let allow_zero = allow_zero_prompt_images || budget.max_images == Some(0);
    if let Message::User { content } = prompt {
        let mut touched_prompt_text = false;
        for part in content.iter_mut() {
            if !is_over_budget(rem_images, rem_bytes, budget) {
                break;
            }
            if !allow_zero && rem_prompt_images <= 1 {
                break;
            }
            match part {
                UserContent::ToolResult(tr) => {
                    for tc in &mut tr.content {
                        if !is_over_budget(rem_images, rem_bytes, budget) {
                            break;
                        }
                        if !allow_zero && rem_prompt_images <= 1 {
                            break;
                        }
                        if let ToolResultContent::Image(img) = tc {
                            let sz = image_payload_bytes(img);
                            *tc = ToolResultContent::text(OMITTED_HISTORY_TOOL_IMAGE_NOTE);
                            rem_images = rem_images.saturating_sub(1);
                            rem_bytes = rem_bytes.saturating_sub(sz);
                            rem_prompt_images = rem_prompt_images.saturating_sub(1);
                            trimmed += 1;
                        }
                    }
                }
                UserContent::Image(img) => {
                    let sz = image_payload_bytes(img);
                    let note = if rem_prompt_images == 1 {
                        OMITTED_OVERSIZE_PROMPT_IMAGE_NOTE
                    } else {
                        OMITTED_PROMPT_IMAGE_NOTE
                    };
                    *part = UserContent::text(format!(" {note} "));
                    rem_images = rem_images.saturating_sub(1);
                    rem_bytes = rem_bytes.saturating_sub(sz);
                    rem_prompt_images = rem_prompt_images.saturating_sub(1);
                    trimmed += 1;
                    touched_prompt_text = true;
                }
                _ => {}
            }
        }
        if touched_prompt_text {
            coalesce_adjacent_user_text(prompt);
        }
    }

    trimmed
}

/// Trims oldest `ToolResultContent::Image` blocks in `settled_history` so persisted session
/// history also stays within a newly learned `budget`.
pub fn trim_settled_history_images(settled_history: &mut [Message], budget: SessionMediaBudget) {
    if !budget.is_active() || settled_history.is_empty() {
        return;
    }
    let mut dummy_prompt = Message::user("");
    let _ = enforce_media_budget(settled_history, &mut dummy_prompt, budget, false);
}

/// Computes `(persistent_session_budget, immediate_retry_budget)` from a provider failure.
///
/// Returns `None` if `(history, prompt)` had zero removable images.
#[must_use]
pub fn compute_recovery_budgets(
    failure: MediaOrPayloadFailure,
    current_budget: SessionMediaBudget,
    total_images: usize,
    total_bytes: usize,
) -> Option<(SessionMediaBudget, SessionMediaBudget)> {
    if total_images == 0 {
        return None;
    }

    match failure {
        MediaOrPayloadFailure::ImageCountExceeded { max } => {
            let (learned_cap, retry_cap) = match max {
                Some(0) => (0, 0),
                Some(explicit) => {
                    let retry = explicit.min(total_images.saturating_sub(1));
                    let learned = explicit.min(total_images.saturating_sub(1)).max(1);
                    (learned, retry)
                }
                None => {
                    let learned = apply_headroom_25(total_images);
                    let retry = learned.min(total_images.saturating_sub(1));
                    (learned, retry)
                }
            };
            let learned = current_budget.merge_tighter(SessionMediaBudget {
                max_images: Some(learned_cap),
                max_media_bytes: None,
            });
            let retry = current_budget.merge_tighter(SessionMediaBudget {
                max_images: Some(retry_cap),
                max_media_bytes: None,
            });
            Some((learned, retry))
        }
        MediaOrPayloadFailure::PayloadTooLarge => {
            let effective_bytes = total_bytes.max(1);
            let learned_bytes = apply_headroom_25(effective_bytes);
            let retry_bytes = learned_bytes.min(effective_bytes.saturating_sub(1));
            let learned = current_budget.merge_tighter(SessionMediaBudget {
                max_images: None,
                max_media_bytes: Some(learned_bytes),
            });
            let retry = current_budget.merge_tighter(SessionMediaBudget {
                max_images: None,
                max_media_bytes: Some(retry_bytes),
            });
            Some((learned, retry))
        }
    }
}

/// Updates `SessionState.media_budget` from a failed multimodal attempt and trims
/// `(retry_history, retry_prompt)` in-place for a single transparent retry.
///
/// Returns `Some(trimmed_image_count)` when at least one image was removed.
pub async fn learn_and_trim_for_retry(
    failure: MediaOrPayloadFailure,
    retry_history: &mut [Message],
    retry_prompt: &mut Message,
    state: &Arc<Mutex<SessionState>>,
) -> Option<usize> {
    let (total_images, total_bytes) = measure_turn_media(retry_history, retry_prompt);
    let current_budget = state.lock().await.media_budget;
    let (learned_budget, retry_budget) =
        compute_recovery_budgets(failure, current_budget, total_images, total_bytes)?;

    let trimmed = enforce_media_budget(retry_history, retry_prompt, retry_budget, true);
    if trimmed == 0 {
        return None;
    }

    {
        let mut state_lock = state.lock().await;
        state_lock.media_budget = learned_budget;
        trim_settled_history_images(&mut state_lock.history, learned_budget);
    }

    Some(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig::message::{ImageMediaType, ProviderCallId, ToolName};

    fn tool_image_msg(call_id: &str, b64: &str) -> Message {
        let tr = rig::message::ToolResult {
            call: ProviderCallId::new(call_id).unwrap().into(),
            name: ToolName::new("mcp__screenshot").unwrap(),
            content: vec![
                ToolResultContent::text(format!("captured {call_id}")),
                ToolResultContent::image_base64(b64.to_string(), Some(ImageMediaType::PNG), None),
            ],
            is_error: false,
        };
        Message::User {
            content: vec![UserContent::ToolResult(tr)],
        }
    }

    fn user_multi_image_msg(b64_list: &[&str]) -> Message {
        let mut content = Vec::new();
        for (i, b64) in b64_list.iter().enumerate() {
            content.push(UserContent::text(format!("Image {}:", i + 1)));
            content.push(UserContent::image_base64(
                (*b64).to_string(),
                Some(ImageMediaType::PNG),
                None,
            ));
        }
        Message::User { content }
    }

    #[test]
    fn classifies_image_count_and_payload_errors_without_false_positives() {
        assert_eq!(
            classify_media_or_payload_error(
                "InvalidRequestError: At most 5 image(s) may be provided in one request."
            ),
            Some(MediaOrPayloadFailure::ImageCountExceeded { max: Some(5) })
        );
        assert_eq!(
            classify_media_or_payload_error("too_many_images: maximum of 2 images allowed"),
            Some(MediaOrPayloadFailure::ImageCountExceeded { max: Some(2) })
        );
        assert_eq!(
            classify_media_or_payload_error("Error: too_many_images"),
            Some(MediaOrPayloadFailure::ImageCountExceeded { max: None })
        );
        assert_eq!(
            classify_media_or_payload_error("HTTP 413 Request Entity Too Large"),
            Some(MediaOrPayloadFailure::PayloadTooLarge)
        );
        assert_eq!(
            classify_media_or_payload_error("Invalid 'input[0].content': string too long"),
            Some(MediaOrPayloadFailure::PayloadTooLarge)
        );
        assert_eq!(
            classify_media_or_payload_error(
                "{\"error\":{\"code\":\"user_request_timeout\",\"message\":\"Request timed out\"}}"
            ),
            Some(MediaOrPayloadFailure::PayloadTooLarge)
        );

        // Structured HTTP 413 / 408 reports
        let rep_413 = rig::error::ErrorReport::new(
            rig::error::ErrorKind::ProviderResponse,
            "upstream gateway rejected body",
        )
        .with_http_status(413);
        assert_eq!(
            classify_prompt_error(&rig::completion::PromptError::Report(rep_413)),
            Some(MediaOrPayloadFailure::PayloadTooLarge)
        );

        let rep_408 = rig::error::ErrorReport::new(
            rig::error::ErrorKind::ProviderResponse,
            "gateway timeout",
        )
        .with_http_status(408);
        assert_eq!(
            classify_prompt_error(&rig::completion::PromptError::Report(rep_408)),
            Some(MediaOrPayloadFailure::PayloadTooLarge)
        );

        // Token context-window overflows and auth/rate-limit errors must NOT match!
        assert_eq!(
            classify_media_or_payload_error(
                "context_length_exceeded: This model's maximum context length is 128000 tokens"
            ),
            None
        );
        assert_eq!(
            classify_media_or_payload_error("429 Too Many Requests: rate limit reached"),
            None
        );
    }

    #[test]
    fn strips_oldest_history_tool_images_before_touching_current_turn_user_images() {
        let b64 = "iVBORw0KGgoAAAANSUhEUg==";
        let mut history = vec![
            Message::user("Turn 1"),
            Message::assistant("Calling screenshot 1"),
            tool_image_msg("call_1", b64),
            Message::assistant("Calling screenshot 2"),
            tool_image_msg("call_2", b64),
            Message::assistant("Done"),
        ];
        let mut prompt = user_multi_image_msg(&[b64, b64]);

        // 4 total images (2 in history, 2 in prompt); cap at 2 -> must strip ONLY the 2 history tool images!
        let trimmed = enforce_media_budget(
            &mut history,
            &mut prompt,
            SessionMediaBudget {
                max_images: Some(2),
                max_media_bytes: None,
            },
            false,
        );
        assert_eq!(trimmed, 2);
        assert_eq!(measure_turn_media(&history, &prompt).0, 2);
        assert_eq!(
            measure_message_media(&prompt).0,
            2,
            "current-turn user images must remain untouched when stripping history tool images suffices"
        );

        // ToolResult wrappers and call_ids in history must stay 100% intact!
        if let Message::User { content } = &history[2]
            && let Some(UserContent::ToolResult(tr)) = content.first()
        {
            assert_eq!(tr.call.to_string(), "call_1");
            assert!(matches!(
                tr.content.get(1),
                Some(ToolResultContent::Text(t)) if t.text == OMITTED_HISTORY_TOOL_IMAGE_NOTE
            ));
        } else {
            panic!("expected intact ToolResult wrapper for call_1");
        }

        // Now tighten cap to 1 -> history has 0 images left, so oldest prompt image is stripped while newest stays!
        let trimmed_prompt = enforce_media_budget(
            &mut history,
            &mut prompt,
            SessionMediaBudget {
                max_images: Some(1),
                max_media_bytes: None,
            },
            false,
        );
        assert_eq!(trimmed_prompt, 1);
        assert_eq!(measure_message_media(&prompt).0, 1);
    }

    #[test]
    fn computes_25_percent_headroom_and_recovers_single_oversize_image_on_retry() {
        assert_eq!(apply_headroom_25(8), 6);
        assert_eq!(apply_headroom_25(4), 3);
        assert_eq!(apply_headroom_25(1), 1);

        // Single huge image (1,000 bytes) triggers HTTP 413:
        // learned cap = 750 bytes; retry cap = 750 bytes -> strips the 1,000-byte image on retry!
        let big = "A".repeat(1_000);
        let mut history = Vec::new();
        let mut prompt = user_multi_image_msg(&[&big]);
        let (total_imgs, total_bytes) = measure_turn_media(&history, &prompt);
        assert_eq!((total_imgs, total_bytes), (1, 1_000));

        let (learned, retry) = compute_recovery_budgets(
            MediaOrPayloadFailure::PayloadTooLarge,
            SessionMediaBudget::default(),
            total_imgs,
            total_bytes,
        )
        .expect("recoverable");
        assert_eq!(learned.max_media_bytes, Some(750));
        assert_eq!(retry.max_media_bytes, Some(750));

        let trimmed = enforce_media_budget(&mut history, &mut prompt, retry, true);
        assert_eq!(trimmed, 1);
        assert_eq!(measure_turn_media(&history, &prompt), (0, 0));

        // On a subsequent turn, a smaller 500-byte image (<= 750 learned cap) still passes pre-flight!
        let small = "A".repeat(500);
        let mut next_prompt = user_multi_image_msg(&[&small]);
        let next_trimmed = enforce_media_budget(&mut history, &mut next_prompt, learned, false);
        assert_eq!(next_trimmed, 0);
        assert_eq!(measure_message_media(&next_prompt).0, 1);
    }
}
