//! Structured AST types and link/media safety policy for `boxxy-viewer`.

/// Controls which hyperlink schemes and media sources the viewer permits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LinkSafetyPolicy {
    /// Standard local terminal/Claw mode: allows `http://`, `https://`, `mailto:`, `file://`,
    /// local `/abs/path` launches, and local `ffmpeg` media thumbnails.
    #[default]
    LocalAndWeb,
    /// Hardened remote-content mode (used by Boxxy News): allows strictly `https://` links,
    /// disables local paths and `ffmpeg`, and restricts images to allowlisted Boxxy HTTPS origins.
    RemoteHttpsOnly,
}

/// Horizontal alignment for a Markdown table column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlignment {
    None,
    Left,
    Center,
    Right,
}

/// A single item inside a coalesced `ImageGallery` or embedded in a `TableCell`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalleryItem {
    pub url: String,
    pub title: String,
    pub alt: String,
    /// Optional inline-formatted caption extracted from the list item or adjacent paragraph.
    pub caption: Option<String>,
}

/// A single cell in a Markdown table, supporting inline text markup and embedded images/media.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableCell {
    /// Inline-formatted text markup in the cell.
    pub markup: String,
    /// Images or media items embedded inside the cell (`![alt](url "title")`).
    pub images: Vec<GalleryItem>,
}

impl TableCell {
    #[must_use]
    pub const fn new(markup: String, images: Vec<GalleryItem>) -> Self {
        Self { markup, images }
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.markup.is_empty() && self.images.is_empty()
    }
}

impl PartialEq<&str> for TableCell {
    fn eq(&self, other: &&str) -> bool {
        self.images.is_empty() && self.markup == *other
    }
}

impl PartialEq<String> for TableCell {
    fn eq(&self, other: &String) -> bool {
        self.images.is_empty() && &self.markup == other
    }
}

/// The Abstract Syntax Tree (AST) representing structured content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentBlock {
    /// A header element with a level (1-6) and its inline-formatted markup.
    Heading { level: u8, markup: String },

    /// A standard paragraph of text with inline markup (`<b>`, `<i>`, `<s>`, `<tt>`, `<a href="...">`).
    Paragraph(String),

    /// A blockquote containing nested `ContentBlock`s (paragraphs, lists, code, nested quotes).
    Blockquote(Vec<Self>),

    /// A list, either ordered (with starting index `start`, usually `1`) or unordered.
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },

    /// A horizontal rule.
    Rule,

    /// A single standalone image.
    Image {
        url: String,
        title: String,
        alt: String,
    },

    /// Multiple images coalesced into a responsive multi-column media gallery.
    ImageGallery { items: Vec<GalleryItem> },

    /// A GitHub-Flavored Markdown table.
    Table {
        alignments: Vec<TableAlignment>,
        headers: Vec<String>,
        rows: Vec<Vec<TableCell>>,
    },

    /// A fenced or indented code block. `lang` is normalized to the first word of the fence
    /// info string (lowercased), and `code` is preserved raw (unescaped) for copy-to-clipboard.
    Code { lang: String, code: String },

    /// Out-of-band structured data (such as `"file_diff"`, `"file_diff_compact"`,
    /// `"file_diff_collapsed"`, or `"list_processes"`).
    Custom { schema: String, raw_payload: String },
}

/// A single item in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    /// The content of the item.
    pub blocks: Vec<ContentBlock>,
    /// Optional task checkbox state (`Some(true)` for `[x]`, `Some(false)` for `[ ]`, `None` for normal).
    pub checked: Option<bool>,
}
