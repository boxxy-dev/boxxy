//! Multimodal user-message construction with cursor-ordered `[Text, Image, Text, Image]` interleaving.

use super::{ATTACHMENTS_CONTEXT_MARKER, extract_user_authored_prompt};
use boxxy_claw_protocol::ImageAttachmentMeta;
use std::borrow::Cow;
use std::fmt::Write as _;

/// Validates a base64 image payload (stripping any accidental `data:<mime>;base64,` prefix
/// or embedded ASCII whitespace, verifying full base64 decoding, and requiring a recognized
/// `PNG`/`JPEG`/`WEBP`/`GIF` magic-byte header via [`rig::message::ImageMediaType::sniff`]).
///
/// Returns `(canonical_standard_base64, media_type)` when valid, or `None` if the payload
/// is empty, corrupted base64, or non-image data.
#[must_use]
pub(crate) fn validate_base64_image(
    raw_b64: &str,
) -> Option<(String, rig::message::ImageMediaType)> {
    use base64::Engine as _;

    let mut trimmed = raw_b64.trim();
    if trimmed.len() > 12
        && trimmed.as_bytes()[..5].eq_ignore_ascii_case(b"data:")
        && let Some(comma_pos) = trimmed[..trimmed.len().min(128)].find(',')
        && trimmed[..comma_pos]
            .to_ascii_lowercase()
            .ends_with(";base64")
    {
        trimmed = trimmed[comma_pos + 1..].trim();
    }

    let clean: Cow<'_, str> = if trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
        Cow::Owned(
            trimmed
                .chars()
                .filter(|c| !c.is_ascii_whitespace())
                .collect(),
        )
    } else {
        Cow::Borrowed(trimmed)
    };
    if clean.is_empty() {
        return None;
    }

    let decoded = if clean.contains('=') {
        base64::engine::general_purpose::STANDARD
            .decode(clean.as_bytes())
            .ok()?
    } else {
        base64::engine::general_purpose::STANDARD
            .decode(clean.as_bytes())
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean.as_bytes()))
            .ok()?
    };

    let media_type = rig::message::ImageMediaType::sniff(&decoded)?;
    let normalized = if clean.len().is_multiple_of(4) {
        clean.into_owned()
    } else {
        base64::engine::general_purpose::STANDARD.encode(&decoded)
    };
    Some((normalized, media_type))
}

#[cfg(test)]
pub(crate) fn sniff_base64_image_media_type(b64: &str) -> Option<rig::message::ImageMediaType> {
    validate_base64_image(b64).map(|(_, media)| media)
}

fn is_valid_at_mention_boundary(line: &str, byte_start: usize, byte_end: usize) -> bool {
    let before_ok = if byte_start == 0 {
        true
    } else {
        line[..byte_start].chars().next_back().is_none_or(|c| {
            c.is_whitespace() || matches!(c, '(' | '[' | ']' | '{' | '}' | '"' | '\'' | ',' | ';')
        })
    };
    if !before_ok {
        return false;
    }

    if byte_end >= line.len() {
        return true;
    }
    let rest = &line[byte_end..];
    let Some(next_ch) = rest.chars().next() else {
        return true;
    };
    if next_ch.is_whitespace()
        || matches!(
            next_ch,
            ',' | ';' | '!' | '?' | ')' | ']' | '}' | '"' | '\''
        )
    {
        return true;
    }
    if next_ch == '.' {
        let after_dot = &rest[1..];
        return after_dot.is_empty()
            || after_dot.chars().next().is_some_and(|c| {
                c.is_whitespace() || matches!(c, ',' | ';' | '!' | '?' | ')' | ']' | '}')
            });
    }
    false
}

/// Finds all non-overlapping `(byte_start, byte_end, image_idx)` token occurrences in `user_head`
/// outside fenced code blocks (` ``` `), prioritizing longer tokens first.
fn find_inline_image_matches(
    user_head: &str,
    image_meta: &[ImageAttachmentMeta],
    images_len: usize,
) -> Vec<(usize, usize, usize)> {
    let mut candidates: Vec<(usize, &str)> = image_meta
        .iter()
        .take(images_len)
        .enumerate()
        .filter(|(_, m)| !m.token.is_empty())
        .map(|(idx, m)| (idx, m.token.as_str()))
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }

    candidates.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));

    let mut matches: Vec<(usize, usize, usize)> = Vec::new();
    let mut active_fence_ticks: Option<usize> = None;
    let mut line_byte_offset = 0usize;

    for raw_line in user_head.split_inclusive('\n') {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        if let Some(fence_len) = active_fence_ticks {
            let trimmed = line.trim();
            let ticks = trimmed.bytes().take_while(|&b| b == b'`').count();
            if ticks >= fence_len && trimmed.len() == ticks {
                active_fence_ticks = None;
            }
            line_byte_offset += raw_line.len();
            continue;
        }
        let trimmed_start = line.trim_start();
        let ticks = trimmed_start.bytes().take_while(|&b| b == b'`').count();
        if ticks >= 3 {
            active_fence_ticks = Some(ticks);
            line_byte_offset += raw_line.len();
            continue;
        }

        if !line.is_empty() {
            for &(img_idx, tok) in &candidates {
                let is_at_mention = tok.starts_with('@');
                let mut from = 0usize;
                while let Some(rel) = line[from..].find(tok) {
                    let local_start = from + rel;
                    let local_end = local_start + tok.len();
                    if is_at_mention && !is_valid_at_mention_boundary(line, local_start, local_end)
                    {
                        from = local_start + 1;
                        continue;
                    }
                    let abs_start = line_byte_offset + local_start;
                    let abs_end = line_byte_offset + local_end;
                    let overlaps = matches
                        .iter()
                        .any(|&(s, e, _)| abs_start < e && abs_end > s);
                    if !overlaps {
                        matches.push((abs_start, abs_end, img_idx));
                    }
                    from = local_end;
                }
            }
        }

        line_byte_offset += raw_line.len();
    }

    matches.sort_unstable_by_key(|&(s, _, _)| s);
    matches
}

#[must_use]
fn format_annotated_image_tag(meta: &ImageAttachmentMeta, one_based_idx: usize) -> String {
    if meta.token.starts_with('@') {
        return meta.token.clone();
    }

    if !meta.token.is_empty() {
        let inner = meta.token.trim_matches(['[', ']']);
        if meta.label.is_empty()
            || meta.label == "Pasted Image"
            || inner.eq_ignore_ascii_case(&meta.label)
            || inner.contains(&meta.label)
        {
            return meta.token.clone();
        }
        let head = inner.split_once(" · ").map_or(inner, |(h, _)| h);
        return format!("[{head}: {}]", meta.label);
    }

    if meta.label.is_empty() || meta.label == "Pasted Image" {
        format!("[Attached Image {one_based_idx}]")
    } else {
        format!("[Attached Image {one_based_idx}: {}]", meta.label)
    }
}

/// Merges msgbar image attachments with `@image.png` workspace references and orders them
/// by their first appearance in the user-authored prompt so UI thumbnails, `current_turn_user_images`,
/// and multimodal `UserContent` blocks all share the exact reading order of the sentence.
#[must_use]
pub(crate) fn merge_and_order_turn_images(
    prompt: &str,
    images: Vec<String>,
    mut meta: Vec<ImageAttachmentMeta>,
    extra_images: Vec<String>,
    extra_meta: &[ImageAttachmentMeta],
) -> (Vec<String>, Vec<ImageAttachmentMeta>) {
    if meta.len() < images.len() {
        meta.resize(images.len(), ImageAttachmentMeta::default());
    } else {
        meta.truncate(images.len());
    }

    let mut pairs: Vec<(String, ImageAttachmentMeta)> = images.into_iter().zip(meta).collect();

    for (idx, b64) in extra_images.into_iter().enumerate() {
        let m = extra_meta.get(idx).cloned().unwrap_or_default();
        if let Some(existing) = pairs
            .iter_mut()
            .find(|(existing_b64, _)| *existing_b64 == b64)
        {
            if existing.1.token.is_empty() && !m.token.is_empty() {
                existing.1 = m;
            }
        } else {
            pairs.push((b64, m));
        }
    }

    if pairs.len() <= 1 {
        return pairs.into_iter().unzip();
    }

    let user_head = extract_user_authored_prompt(prompt);
    let current_meta: Vec<ImageAttachmentMeta> = pairs.iter().map(|(_, m)| m.clone()).collect();
    let matches = find_inline_image_matches(user_head, &current_meta, pairs.len());

    let mut first_pos = vec![usize::MAX; pairs.len()];
    for (byte_start, _, img_idx) in matches {
        if first_pos[img_idx] == usize::MAX {
            first_pos[img_idx] = byte_start;
        }
    }

    let mut indexed: Vec<(usize, usize, String, ImageAttachmentMeta)> = pairs
        .into_iter()
        .enumerate()
        .map(|(orig_idx, (b64, m))| (first_pos[orig_idx], orig_idx, b64, m))
        .collect();
    indexed.sort_by_key(|&(pos, orig_idx, _, _)| (pos, orig_idx));

    let mut out_images = Vec::with_capacity(indexed.len());
    let mut out_meta = Vec::with_capacity(indexed.len());
    for (_, _, b64, m) in indexed {
        out_images.push(b64);
        out_meta.push(m);
    }
    (out_images, out_meta)
}

/// Annotates inline `[Image N]` tokens with filenames (e.g. `[Image 1: diagram.png]`) for
/// `SessionState.history` text persistence so subsequent turns retain image filenames and positions
/// without re-sending multi-megabyte base64 payloads on every future turn.
#[must_use]
pub(crate) fn annotate_prompt_for_history(
    prompt_with_attachments: &str,
    images_len: usize,
    image_meta: &[ImageAttachmentMeta],
) -> String {
    if images_len == 0 {
        return prompt_with_attachments.to_string();
    }

    let (user_head, attachments_tail) = prompt_with_attachments
        .find(ATTACHMENTS_CONTEXT_MARKER)
        .map_or((prompt_with_attachments, ""), |idx| {
            (
                &prompt_with_attachments[..idx],
                &prompt_with_attachments[idx..],
            )
        });

    let matches = find_inline_image_matches(user_head, image_meta, images_len);
    let mut mentioned = vec![false; images_len];
    let mut out = String::with_capacity(prompt_with_attachments.len() + 64);
    let mut cursor = 0usize;

    for (b_start, b_end, img_idx) in matches {
        out.push_str(&user_head[cursor..b_start]);
        let meta = image_meta.get(img_idx).cloned().unwrap_or_default();
        out.push_str(&format_annotated_image_tag(&meta, img_idx + 1));
        mentioned[img_idx] = true;
        cursor = b_end;
    }
    out.push_str(&user_head[cursor..]);

    for (img_idx, was_mentioned) in mentioned.into_iter().enumerate() {
        if !was_mentioned {
            let meta = image_meta.get(img_idx).cloned().unwrap_or_default();
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(&format_annotated_image_tag(&meta, img_idx + 1));
        }
    }

    out.push_str(attachments_tail);
    out
}

/// Builds a multimodal `rig::message::Message::User` that interleaves `UserContent::Text` and
/// `UserContent::Image` blocks at the exact cursor positions of `[Image N]` and `@image.png`
/// tokens, keeping `--- ATTACHMENTS ---` and `## CURRENT TURN CONTEXT` cleanly after the user's
/// visual prompt.
#[must_use]
pub(crate) fn build_interleaved_user_message(
    prompt_with_attachments: &str,
    turn_tail: &str,
    images: Vec<String>,
    image_meta: &[ImageAttachmentMeta],
) -> rig::message::Message {
    if images.is_empty() {
        return rig::message::Message::user(format!("{prompt_with_attachments}{turn_tail}"));
    }

    let (user_head, attachments_tail) = prompt_with_attachments
        .find(ATTACHMENTS_CONTEXT_MARKER)
        .map_or((prompt_with_attachments, ""), |idx| {
            (
                &prompt_with_attachments[..idx],
                &prompt_with_attachments[idx..],
            )
        });

    let matches = find_inline_image_matches(user_head, image_meta, images.len());
    let mut validated: Vec<Option<(String, rig::message::ImageMediaType)>> = images
        .into_iter()
        .map(|b64| validate_base64_image(&b64))
        .collect();
    let was_valid: Vec<bool> = validated.iter().map(Option::is_some).collect();
    let mut emitted = vec![false; validated.len()];
    let mut contents: Vec<rig::message::UserContent> = Vec::with_capacity(validated.len() * 2 + 1);
    let mut text_buf = String::new();
    let mut cursor = 0usize;

    for (b_start, b_end, img_idx) in matches {
        text_buf.push_str(&user_head[cursor..b_start]);
        cursor = b_end;
        let one_based = img_idx + 1;

        // Emit the heavy base64 image payload at its first inline anchor; subsequent references
        // to the same token keep `[Image N: filename]` text without duplicating vision tokens.
        // Corrupt or non-image payloads are replaced pre-flight with an explicit text note.
        if !emitted[img_idx] {
            emitted[img_idx] = true;
            if let Some((clean_b64, media_type)) = validated[img_idx].take() {
                let meta = image_meta.get(img_idx).cloned().unwrap_or_default();
                let tag = format_annotated_image_tag(&meta, one_based);
                text_buf.push_str(&tag);
                if !text_buf.is_empty() {
                    contents.push(rig::message::UserContent::text(std::mem::take(
                        &mut text_buf,
                    )));
                }
                contents.push(rig::message::UserContent::image_base64(
                    clean_b64,
                    Some(media_type),
                    None,
                ));
            } else {
                let _ = write!(
                    text_buf,
                    "[Image {one_based} omitted: corrupted or unsupported image data]"
                );
            }
        } else if was_valid[img_idx] {
            let meta = image_meta.get(img_idx).cloned().unwrap_or_default();
            text_buf.push_str(&format_annotated_image_tag(&meta, one_based));
        } else {
            let _ = write!(
                text_buf,
                "[Image {one_based} omitted: corrupted or unsupported image data]"
            );
        }
    }

    text_buf.push_str(&user_head[cursor..]);

    // Fallback: any image without an inline token in `user_head` (e.g. legacy history recall or
    // programmatic submission) is attached immediately after the user prompt and BEFORE turn context.
    for (img_idx, item) in validated.into_iter().enumerate() {
        if !emitted[img_idx] {
            let one_based = img_idx + 1;
            if !text_buf.is_empty() {
                text_buf.push_str("\n\n");
            }
            if let Some((clean_b64, media_type)) = item {
                let meta = image_meta.get(img_idx).cloned().unwrap_or_default();
                let tag = format_annotated_image_tag(&meta, one_based);
                text_buf.push_str(&tag);
                contents.push(rig::message::UserContent::text(std::mem::take(
                    &mut text_buf,
                )));
                contents.push(rig::message::UserContent::image_base64(
                    clean_b64,
                    Some(media_type),
                    None,
                ));
            } else {
                let _ = write!(
                    text_buf,
                    "[Image {one_based} omitted: corrupted or unsupported image data]"
                );
            }
        }
    }

    text_buf.push_str(attachments_tail);
    text_buf.push_str(turn_tail);
    if !text_buf.is_empty() {
        contents.push(rig::message::UserContent::text(text_buf));
    }

    rig::message::Message::User { content: contents }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_part_summary(msg: &rig::message::Message) -> Vec<String> {
        let rig::message::Message::User { content } = msg else {
            panic!("expected User message");
        };
        content
            .iter()
            .map(|part| match part {
                rig::message::UserContent::Text(t) => format!("TEXT({})", t.text),
                rig::message::UserContent::Image(img) => {
                    let b64 = match &img.data {
                        rig::message::DocumentSourceKind::Base64(s) => s.as_str(),
                        _ => "other",
                    };
                    format!("IMAGE({b64},{:?})", img.media_type)
                }
                _ => "OTHER".to_string(),
            })
            .collect()
    }

    #[test]
    fn sniffs_jpeg_webp_gif_and_png_and_rejects_corrupt_or_non_image_base64() {
        assert_eq!(
            sniff_base64_image_media_type("/9j/4AAQSkZJRgABAQ=="),
            Some(rig::message::ImageMediaType::JPEG)
        );
        assert_eq!(
            sniff_base64_image_media_type("UklGRh4AAABXRUJQVlA4"),
            Some(rig::message::ImageMediaType::WEBP)
        );
        assert_eq!(
            sniff_base64_image_media_type(
                "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"
            ),
            Some(rig::message::ImageMediaType::GIF)
        );
        assert_eq!(
            sniff_base64_image_media_type("iVBORw0KGgoAAAANSUhEUg=="),
            Some(rig::message::ImageMediaType::PNG)
        );
        // Unpadded valid base64 + accidental data-URI prefix + embedded newlines normalize cleanly
        let (norm_png, media) =
            validate_base64_image("data:image/png;base64,iVBORw0KGgoA\nAAANSUhEUg")
                .expect("unpadded data-URI PNG should normalize");
        assert_eq!(media, rig::message::ImageMediaType::PNG);
        assert_eq!(norm_png, "iVBORw0KGgoAAAANSUhEUg==");

        // Corrupt base64, truncated mid-quantum base64, and non-image base64 (text/PDF) must return None
        assert_eq!(sniff_base64_image_media_type(""), None);
        assert_eq!(sniff_base64_image_media_type("not!valid@base64###"), None);
        assert_eq!(sniff_base64_image_media_type("R0lGODlhAQABAIAAAP"), None);
        assert_eq!(sniff_base64_image_media_type("SGVsbG8gd29ybGQh"), None); // "Hello world!"
        assert_eq!(sniff_base64_image_media_type("JVBERi0xLjQK"), None); // "%PDF-1.4\n"
    }

    #[test]
    fn omits_corrupt_or_non_image_payloads_pre_flight_while_keeping_valid_siblings() {
        let valid_png = "iVBORw0KGgoAAAANSUhEUg==".to_string();
        let corrupt_b64 = "%%%corrupt-base64%%%".to_string();
        let non_image_pdf_b64 = "JVBERi0xLjQK".to_string();
        let meta = vec![
            ImageAttachmentMeta {
                token: "[Image 1 · broken.png]".to_string(),
                label: "broken.png".to_string(),
            },
            ImageAttachmentMeta {
                token: "[Image 2 · valid.png]".to_string(),
                label: "valid.png".to_string(),
            },
            ImageAttachmentMeta {
                token: String::new(),
                label: "disguised.png".to_string(),
            },
        ];

        let msg = build_interleaved_user_message(
            "Inspect [Image 1 · broken.png] alongside [Image 2 · valid.png]",
            "\n\nCWD: `/workspace`",
            vec![corrupt_b64, valid_png.clone(), non_image_pdf_b64],
            &meta,
        );

        let parts = collect_part_summary(&msg);
        assert_eq!(
            parts,
            vec![
                "TEXT(Inspect [Image 1 omitted: corrupted or unsupported image data] alongside [Image 2 · valid.png])".to_string(),
                format!("IMAGE({valid_png},Some(PNG))"),
                "TEXT([Image 3 omitted: corrupted or unsupported image data]\n\nCWD: `/workspace`)".to_string(),
            ]
        );
    }

    #[test]
    fn interleaves_multiple_inline_images_before_turn_context_and_deduplicates_repeats() {
        let jpg_a = "/9j/4AAQSkZJRgABAQ==".to_string();
        let png_b = "iVBORw0KGgoAAAANSUhEUg==".to_string();
        let meta = vec![
            ImageAttachmentMeta {
                token: "[Image 1 · chart_a.jpg]".to_string(),
                label: "chart_a.jpg".to_string(),
            },
            ImageAttachmentMeta {
                token: "[Image 2 · diagram_b.png]".to_string(),
                label: "diagram_b.png".to_string(),
            },
        ];

        let msg = build_interleaved_user_message(
            "what is this? [Image 1 · chart_a.jpg] and what is that? [Image 2 · diagram_b.png] vs [Image 1 · chart_a.jpg]",
            "\n\n## CURRENT TURN CONTEXT\nCWD: `/workspace`",
            vec![jpg_a.clone(), png_b.clone()],
            &meta,
        );

        let parts = collect_part_summary(&msg);
        assert_eq!(
            parts,
            vec![
                "TEXT(what is this? [Image 1 · chart_a.jpg])".to_string(),
                format!("IMAGE({jpg_a},Some(JPEG))"),
                "TEXT( and what is that? [Image 2 · diagram_b.png])".to_string(),
                format!("IMAGE({png_b},Some(PNG))"),
                "TEXT( vs [Image 1 · chart_a.jpg]\n\n## CURRENT TURN CONTEXT\nCWD: `/workspace`)"
                    .to_string(),
            ]
        );
    }

    #[test]
    fn handles_mixed_at_file_mentions_adjacent_tokens_and_code_fences_without_empty_text_parts() {
        let png_1 = "iVBORw0KGgoAAAANSUhEUg==".to_string();
        let webp_2 = "UklGRh4AAABXRUJQVlA4".to_string();
        let prompt = "```md\n[Image 1]\n```\n[Image 1]@assets/mockup.webp done";

        let (ordered_imgs, ordered_meta) = merge_and_order_turn_images(
            prompt,
            vec![png_1.clone()],
            vec![ImageAttachmentMeta {
                token: "[Image 1]".to_string(),
                label: "Pasted Image".to_string(),
            }],
            vec![webp_2.clone()],
            &[ImageAttachmentMeta {
                token: "@assets/mockup.webp".to_string(),
                label: "mockup.webp".to_string(),
            }],
        );

        let msg = build_interleaved_user_message(prompt, "", ordered_imgs, &ordered_meta);
        let parts = collect_part_summary(&msg);
        assert_eq!(
            parts,
            vec![
                "TEXT(```md\n[Image 1]\n```\n[Image 1])".to_string(),
                format!("IMAGE({png_1},Some(PNG))"),
                "TEXT(@assets/mockup.webp)".to_string(),
                format!("IMAGE({webp_2},Some(WEBP))"),
                "TEXT( done)".to_string(),
            ]
        );
    }

    #[test]
    fn places_mentionless_fallback_images_before_attachments_and_turn_context() {
        let png = "iVBORw0KGgoAAAANSUhEUg==".to_string();
        let msg = build_interleaved_user_message(
            "inspect this\n\n--- ATTACHMENTS ---\n\n**[File 1] · app.rs**\n```text\nfn main() {}\n```",
            "\n\nTerminal Snapshot:\n```\n$ ls\n```",
            vec![png.clone()],
            &[ImageAttachmentMeta {
                token: String::new(),
                label: "capture.png".to_string(),
            }],
        );

        let parts = collect_part_summary(&msg);
        assert_eq!(
            parts,
            vec![
                "TEXT(inspect this\n\n[Attached Image 1: capture.png])".to_string(),
                format!("IMAGE({png},Some(PNG))"),
                "TEXT(\n\n--- ATTACHMENTS ---\n\n**[File 1] · app.rs**\n```text\nfn main() {}\n```\n\nTerminal Snapshot:\n```\n$ ls\n```)".to_string(),
            ]
        );
    }
}
