//! Native Rune `StructuredViewer` state, action dispatcher, and block-tree renderer.

mod actions;
mod block_id;
mod chrome;
pub mod code;
mod demo;
pub mod diff;
pub mod gallery;
mod media_host;
pub mod mermaid;
mod processes;
pub mod table;

pub use actions::{ViewerAction, ViewerEffect};
pub use block_id::BlockId;
pub use demo::demo_viewer_state;
pub use media_host::{MediaCommand, MediaHost, media_host_view};
pub use processes::process_table;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use rune::{El, TextStyle, Tx, col, el, memo, rich, row, text};
use rune_kit::Kit;

use crate::cache::{get_or_parse_markdown, is_allowed_link, is_allowed_media_url};
use crate::highlight::code_blocks_policy_generation;
use crate::media::media_revision;
use crate::parser::blocks::{ContentBlock, LinkSafetyPolicy, ListItem};
use crate::parser::inline::decode_inline_markup;
use crate::parser::markdown::parse_markdown;
use crate::stream::{has_gallery, needs_full_parse, settled_len};
use diff::DiffUiState;

/// How long a copy button shows its tick.
const TICK_SECS: f64 = 1.5;

/// What the reader opened and closed. Owners may keep it longer than the viewer itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewerUi {
    /// Whether a code block is collapsed.
    pub code: HashMap<BlockId, bool>,
    pub diffs: HashMap<BlockId, DiffUiState>,
    /// Counts changes.
    revision: u64,
}

impl ViewerUi {
    /// Applies a switch. Returns `false` when `action` is not one.
    pub fn apply(&mut self, action: &ViewerAction) -> bool {
        match action {
            ViewerAction::SetCodeCollapsed(id, collapsed) => {
                self.code.insert(id.clone(), *collapsed);
            }
            ViewerAction::SetDiffExpanded(id, expanded) => {
                self.diffs.entry(id.clone()).or_default().expanded = Some(*expanded);
            }
            ViewerAction::SetDiffCompact(id, compact) => {
                self.diffs.entry(id.clone()).or_default().compact = Some(*compact);
            }
            ViewerAction::SetDiffOriginal(id, open) => {
                self.diffs.entry(id.clone()).or_default().original_open = *open;
            }
            _ => return false,
        }
        self.revision += 1;
        true
    }
}

/// Persistent view state for a `StructuredViewer` instance.
#[derive(Debug, Clone)]
pub struct StructuredViewerState {
    pub blocks: Arc<Vec<ContentBlock>>,
    pub raw_markdown: String,
    pub is_streaming: bool,
    pub link_safety: LinkSafetyPolicy,
    pub ui: ViewerUi,
    /// The block whose copy button shows a tick.
    pub copied: Option<BlockId>,
    copied_until: Option<f64>,
    /// While streaming, this many blocks are final, and end at this byte of the text.
    settled: (usize, usize),
    /// Names the text the settled blocks belong to.
    epoch: u64,
}

impl Default for StructuredViewerState {
    fn default() -> Self {
        Self::new()
    }
}

fn next_epoch() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl StructuredViewerState {
    #[must_use]
    pub fn new() -> Self {
        Self::with_policy(LinkSafetyPolicy::LocalAndWeb)
    }

    /// Creates a hardened viewer for untrusted/remote Markdown (e.g. Boxxy News).
    #[must_use]
    pub fn new_remote_safe() -> Self {
        Self::with_policy(LinkSafetyPolicy::RemoteHttpsOnly)
    }

    #[must_use]
    pub fn with_policy(link_safety: LinkSafetyPolicy) -> Self {
        Self {
            blocks: Arc::default(),
            raw_markdown: String::new(),
            is_streaming: false,
            link_safety,
            ui: ViewerUi::default(),
            copied: None,
            copied_until: None,
            settled: (0, 0),
            epoch: 0,
        }
    }

    /// Replaces the viewer's Markdown content using the collision-safe `AST_CACHE`.
    pub fn set_markdown(&mut self, markdown: &str) {
        self.raw_markdown.clear();
        self.raw_markdown.push_str(markdown);
        self.is_streaming = false;
        self.settled = (0, 0);
        self.blocks = get_or_parse_markdown(markdown);
    }

    /// Sets streaming Markdown content without polluting the settled `AST_CACHE`. Text that
    /// continues the current text costs no more than [`Self::append_markdown_stream`].
    pub fn set_streaming_markdown(&mut self, markdown: &str) {
        if !self.is_streaming || !markdown.starts_with(&self.raw_markdown) {
            self.start_stream();
        }
        let from = self.raw_markdown.len();
        self.append_markdown_stream(&markdown[from..]);
    }

    fn start_stream(&mut self) {
        self.raw_markdown.clear();
        self.blocks = Arc::default();
        self.settled = (0, 0);
        self.is_streaming = true;
    }

    /// Appends a streaming Markdown chunk and parses only the part that can still change.
    pub fn append_markdown_stream(&mut self, chunk: &str) {
        if !self.is_streaming {
            self.start_stream();
        }
        self.raw_markdown.push_str(chunk);

        let (mut count, mut bytes) = self.settled;
        let mut parsed = parse_markdown(&self.raw_markdown[bytes..]);
        if needs_full_parse(&self.raw_markdown[bytes..]) || has_gallery(&parsed) {
            if bytes > 0 {
                parsed = parse_markdown(&self.raw_markdown);
            }
            self.settled = (0, 0);
            self.blocks = Arc::new(parsed);
            return;
        }
        let blocks = Arc::make_mut(&mut self.blocks);
        blocks.truncate(count);
        blocks.append(&mut parsed);
        if let Some(len) = settled_len(&self.raw_markdown[bytes..]) {
            // Everything but what the last block turned into.
            let settled = &self.raw_markdown[bytes..bytes + len];
            count += parse_markdown(settled).len();
            bytes += len;
            if count <= blocks.len() {
                self.settled = (count, bytes);
                self.epoch = next_epoch();
            }
        }
    }

    #[cfg(test)]
    pub(crate) const fn settled_blocks(&self) -> usize {
        self.settled.0
    }

    /// Replaces the viewer's blocks directly (e.g., for `ContentBlock::Custom` diff cards).
    pub fn set_blocks(&mut self, blocks: Vec<ContentBlock>) {
        self.raw_markdown.clear();
        self.is_streaming = false;
        self.settled = (0, 0);
        self.blocks = Arc::new(blocks);
    }

    /// Appends a custom block (e.g., a `file_diff` payload) after existing blocks.
    pub fn push_block(&mut self, block: ContentBlock) {
        Arc::make_mut(&mut self.blocks).push(block);
    }

    /// Applies a `ViewerAction`. Returns the work that needs the app, once the safety policy
    /// allows it.
    pub fn apply_action(&mut self, action: ViewerAction) -> Option<ViewerEffect> {
        if self.ui.apply(&action) {
            return None;
        }
        if let ViewerAction::Copy(id, _) = &action {
            self.copied = Some(id.clone());
            self.copied_until = None;
        }
        action.into_effect(self.link_safety)
    }

    /// Takes the tick off a copy button when its time is up. Returns `true` when it did.
    pub fn tick(&mut self, now: f64) -> bool {
        if self.copied.is_none() || now < *self.copied_until.get_or_insert(now + TICK_SECS) {
            return false;
        }
        self.copied = None;
        self.copied_until = None;
        true
    }

    /// When [`Self::tick`] must run next.
    #[must_use]
    pub fn next_due(&self) -> Option<f64> {
        self.copied.as_ref()?;
        Some(self.copied_until.unwrap_or(0.0))
    }
}

impl ViewerAction {
    /// The work an action asks of the app, or nothing when `policy` forbids it.
    #[must_use]
    pub fn into_effect(self, policy: LinkSafetyPolicy) -> Option<ViewerEffect> {
        let media = |url: &str| is_allowed_media_url(url, policy);
        match self {
            Self::Copy(_, text) => Some(ViewerEffect::Copy(text)),
            Self::OpenLink(url) => {
                is_allowed_link(&url, policy).then_some(ViewerEffect::OpenLink(url))
            }
            Self::OpenImages { items, index } => (index < items.len()
                && items.iter().all(|item| media(&item.url)))
            .then_some(ViewerEffect::OpenImages {
                items,
                index,
                policy,
            }),
            Self::OpenMedia(url) => media(&url).then_some(ViewerEffect::OpenMedia(url)),
            Self::OpenMediaMenu { item, at } => {
                media(&item.url).then_some(ViewerEffect::OpenMediaMenu { item, at, policy })
            }
            Self::SetCodeCollapsed(..)
            | Self::SetDiffExpanded(..)
            | Self::SetDiffCompact(..)
            | Self::SetDiffOriginal(..) => None,
        }
    }
}

type OnAction<S> = Rc<dyn Fn(&mut S, ViewerAction, &mut Tx)>;

/// What every block is drawn with.
struct ViewCx<'a, S> {
    state: &'a StructuredViewerState,
    kit: &'a Kit,
    tok: &'a BoxxyTokens,
    on_action: OnAction<S>,
}

/// Renders a `StructuredViewerState` into a native Rune `El` tree for `avail_width` logical points.
#[must_use]
pub fn structured_viewer_view<S: 'static>(
    state: &StructuredViewerState,
    avail_width: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, ViewerAction, &mut Tx) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let cx = ViewCx {
        state,
        kit,
        tok: &tok,
        on_action: Rc::new(on_action),
    };
    let block = |i: usize| cx.block(&BlockId::root(i), &state.blocks[i], avail_width);
    let mut root = col().key("structured-viewer").w_full().gap(10.0);

    let settled = if state.is_streaming {
        state.settled.0
    } else {
        0
    };
    if settled > 0 {
        // Only the tail is built again for each piece of text that arrives.
        let version = (
            (state.epoch, state.ui.revision, &state.copied),
            (
                avail_width.to_bits(),
                tok.text_scale.to_bits(),
                &tok.theme_id,
            ),
            [tok.accent, tok.window_fg, tok.card_bg]
                .map(|c| [c.r, c.g, c.b, c.a].map(f32::to_bits)),
            (code_blocks_policy_generation(), media_revision()),
        );
        root = root.child(memo("viewer-settled", version, || {
            col()
                .key("viewer-settled")
                .w_full()
                .gap(10.0)
                .children((0..settled).map(block))
        }));
    }
    root.children((settled..state.blocks.len()).map(block))
}

impl<S: 'static> ViewCx<'_, S> {
    fn block(&self, id: &BlockId, block: &ContentBlock, width: f32) -> El {
        let tok = self.tok;
        match block {
            ContentBlock::Heading { level, markup } => {
                // GTK scales each heading twice: once by its CSS class, once by its Pango size.
                let factor = match level {
                    1 => 1.75 * 1.60,
                    2 => 1.40 * 1.35,
                    3 => 1.20 * 1.18,
                    4 => 1.08 * 1.06,
                    _ => 1.0,
                };
                let style = type_scale::em(factor, 700.0);
                self.prose(
                    format!("md-h{level}-{id}"),
                    markup,
                    style.lh(style.size * 1.35),
                )
            }
            ContentBlock::Paragraph(markup) => {
                self.prose(format!("md-p-{id}"), markup, type_scale::BODY.lh(22.0))
            }
            ContentBlock::Blockquote(inner) => row()
                .key(format!("md-quote-{id}"))
                .w_full()
                .gap(10.0)
                .px(10.0)
                .py(8.0)
                .radius(6.0)
                .fill(tok.sidebar_bg.alpha(0.6))
                .child(el().w(3.0).radius(2.0).fill(tok.secondary))
                .child(col().grow(1.0).min_w(0.0).gap(6.0).children(self.children(
                    id,
                    inner,
                    width - 33.0,
                ))),
            ContentBlock::List {
                ordered,
                start,
                items,
            } => self.list(id, ordered.then_some(*start), items, width),
            ContentBlock::Rule => el()
                .key(format!("md-rule-{id}"))
                .w_full()
                .h(2.0)
                .radius(1.0)
                .fill(tok.ink_border.alpha(0.45)),
            ContentBlock::Code { lang, code } if lang == "mermaid" => {
                self.mermaid_block(id, code, width)
            }
            ContentBlock::Code { lang, code } => self.code_block(id, lang, code),
            ContentBlock::Table {
                alignments,
                headers,
                rows,
            } => self.table(id, alignments, headers, rows),
            ContentBlock::Image { url, title, alt } => self.standalone_image(id, url, title, alt),
            ContentBlock::ImageGallery { items } => self.gallery(id, items, width),
            ContentBlock::Custom {
                schema,
                raw_payload,
            } => match schema.as_str() {
                "file_diff" | "file_diff_compact" | "file_diff_collapsed" => {
                    self.diff_card(id, schema, raw_payload, width)
                }
                "list_processes" => {
                    process_table(format!("process-table-{id}"), raw_payload, self.kit)
                }
                _ => el()
                    .key(format!("md-custom-{id}"))
                    .w_full()
                    .px(10.0)
                    .py(8.0)
                    .radius(8.0)
                    .fill(tok.card_bg)
                    .border(tok.border_width, tok.ink_border)
                    .child(
                        text(format!("[{schema}]"))
                            .font(tok.scaled(type_scale::BODY.mono()))
                            .color(tok.secondary_readable),
                    ),
            },
        }
    }

    fn children<'b>(
        &'b self,
        id: &'b BlockId,
        blocks: &'b [ContentBlock],
        width: f32,
    ) -> impl Iterator<Item = El> + 'b {
        let width = width.max(120.0);
        blocks
            .iter()
            .enumerate()
            .map(move |(i, block)| self.block(&id.child(i), block, width))
    }

    fn list(&self, id: &BlockId, start: Option<u64>, items: &[ListItem], width: f32) -> El {
        let tok = self.tok;
        let rows = items.iter().enumerate().map(|(i, item)| {
            let marker = match (item.checked, start) {
                (Some(true), _) => "[x]".to_string(),
                (Some(false), _) => "[ ]".to_string(),
                (None, Some(start)) => format!("{}.", start + i as u64),
                (None, None) => "•".to_string(),
            };
            row()
                .key(format!("md-li-{id}-{i}"))
                .w_full()
                .gap(8.0)
                .child(
                    text(marker)
                        .font(tok.scaled(type_scale::BODY.mono()))
                        .color(if item.checked == Some(true) {
                            tok.success_text
                        } else {
                            tok.accent
                        }),
                )
                .child(col().grow(1.0).min_w(0.0).gap(4.0).children(self.children(
                    &id.child(i),
                    &item.blocks,
                    width - 32.0,
                )))
        });
        col()
            .key(format!("md-list-{id}"))
            .w_full()
            .gap(5.0)
            .children(rows)
    }

    fn prose(&self, key: String, markup: &str, font: TextStyle) -> El {
        self.rich_text(markup)
            .key(key)
            .w_full()
            .font(self.tok.scaled(font))
            .color(self.tok.window_fg)
    }

    /// Selectable text with its styles and the links the policy allows.
    fn rich_text(&self, markup: &str) -> El {
        let decoded = decode_inline_markup(markup, self.tok, self.state.link_safety);
        let mut out = rich(decoded.plain, decoded.spans).selectable(true);
        if decoded.links.is_empty() {
            return out;
        }
        for link in decoded.links {
            out = out.link(link);
        }
        let on_action = self.on_action.clone();
        out.on_link(move |s: &mut S, url: &str, tx: &mut Tx| {
            on_action(s, ViewerAction::OpenLink(url.to_string()), tx);
        })
    }
}
