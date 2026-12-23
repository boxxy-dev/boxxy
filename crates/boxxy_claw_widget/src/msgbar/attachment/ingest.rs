//! Reads picked, dropped and pasted files into attachments. [`IngestRequest::run`] blocks, so it
//! belongs on a worker thread.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use super::{
    AttachmentContent, MAX_ATTACHMENTS_PER_MESSAGE, MAX_SINGLE_ATTACHMENT_BYTES,
    MAX_TEXT_SNIPPET_BYTES, detect_image_mime, truncate_text,
};

/// How much of a file is searched for NUL bytes, which text does not have.
const BINARY_PROBE_BYTES: usize = 8 * 1024;

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];

const UNSUPPORTED_EXTENSIONS: &[&str] = &[
    "bmp", "ico", "tif", "tiff", "avif", "heic", "heif", "jxl", "pdf", "doc", "docx", "xls",
    "xlsx", "ppt", "pptx", "zip", "tar", "gz", "xz", "zst", "7z", "rar", "mp3", "wav", "ogg",
    "flac", "mp4", "mkv", "webm", "mov",
];

/// Extensions the file picker offers besides images.
pub const TEXT_EXTENSIONS: &[&str] = &[
    "rs", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "go", "c", "h", "cpp", "hpp", "cc", "java",
    "kt", "swift", "zig", "nix", "lua", "rb", "php", "cs", "sh", "bash", "zsh", "fish", "nu",
    "toml", "yaml", "yml", "json", "jsonc", "jsonl", "md", "txt", "log", "csv", "tsv", "sql",
    "html", "css", "scss", "xml", "ui", "conf", "cfg", "ini", "env", "lock",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IngestSource {
    Picker,
    /// Dropped, or copied in a file manager.
    Drop,
    /// The paths come from pasted text, which is pasted as it was if a file is missing.
    PastedText(String),
}

/// Files to read for one composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestRequest {
    pub id: u64,
    pub source: IngestSource,
    pub paths: Vec<PathBuf>,
    /// Dropped files below this folder become `@path` mentions. `None` in Incognito.
    pub mention_root: Option<PathBuf>,
}

/// What reading the files of an [`IngestRequest`] produced, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestBatch {
    pub id: u64,
    pub items: Vec<IngestItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IngestItem {
    Attach {
        label: String,
        content: AttachmentContent,
    },
    /// `@path` tokens to insert as text.
    Mentions(String),
    Paste(String),
    /// Something the user should know. The files it is about were not attached.
    Rejected(String),
    Notice(String),
}

enum ReadError {
    Folder,
    Empty,
    TooLarge,
    Missing,
    Io,
}

impl IngestRequest {
    #[must_use]
    pub fn run(self) -> IngestBatch {
        let items = match self.source {
            IngestSource::PastedText(raw) => read_pasted_images(&self.paths, raw),
            IngestSource::Picker => read_files(self.paths),
            IngestSource::Drop => {
                let (mentions, files) = split_mentions(self.paths, self.mention_root.as_deref());
                let mut items = Vec::new();
                if !mentions.is_empty() {
                    items.push(IngestItem::Mentions(mentions.join(" ")));
                }
                items.extend(read_files(files));
                items
            }
        };
        IngestBatch { id: self.id, items }
    }
}

/// Splits off what a mention describes better than a copy: folders, and files the agent can read
/// itself. A path with spaces cannot be mentioned.
fn split_mentions(paths: Vec<PathBuf>, root: Option<&Path>) -> (Vec<String>, Vec<PathBuf>) {
    let Some(root) = root else {
        return (Vec::new(), paths);
    };
    let mut mentions = Vec::new();
    let mut files = Vec::new();
    for path in paths {
        let inside = path
            .strip_prefix(root)
            .ok()
            .filter(|rel| !rel.as_os_str().is_empty());
        let shown = inside.unwrap_or(&path).to_string_lossy().into_owned();
        if !is_image_path(&path)
            && !shown.contains(char::is_whitespace)
            && (inside.is_some() || path.is_dir())
        {
            mentions.push(format!("@{shown}"));
        } else {
            files.push(path);
        }
    }
    (mentions, files)
}

fn read_files(mut paths: Vec<PathBuf>) -> Vec<IngestItem> {
    let mut items = Vec::new();
    if paths.len() > MAX_ATTACHMENTS_PER_MESSAGE {
        paths.truncate(MAX_ATTACHMENTS_PER_MESSAGE);
        items.push(IngestItem::Rejected(format!(
            "Only the first {MAX_ATTACHMENTS_PER_MESSAGE} files were attached (limit per message)."
        )));
    }
    for path in paths {
        read_file(&path, &mut items);
    }
    items
}

fn read_file(path: &Path, items: &mut Vec<IngestItem>) {
    let label = display_name(path, "File");
    let bytes = match read_bounded(path, MAX_SINGLE_ATTACHMENT_BYTES) {
        Ok(bytes) => bytes,
        Err(err) => {
            items.push(IngestItem::Rejected(match err {
                ReadError::Folder => format!(
                    "'{label}' is a folder — use @folder in the message box to reference directories."
                ),
                ReadError::Empty => format!("'{label}' is empty and cannot be attached."),
                ReadError::TooLarge => too_large(&label),
                ReadError::Missing | ReadError::Io => format!("Failed to read '{label}'."),
            }));
            return;
        }
    };
    if detect_image_mime(&bytes).is_some() {
        items.push(IngestItem::Attach {
            label,
            content: AttachmentContent::Image(bytes.into()),
        });
        return;
    }
    let is_binary = bytes[..bytes.len().min(BINARY_PROBE_BYTES)].contains(&0);
    if is_binary || has_extension(path, UNSUPPORTED_EXTENSIONS) {
        items.push(IngestItem::Rejected(format!(
            "Unsupported file '{label}' — attach PNG, JPEG, WebP, or GIF images, or UTF-8 text and code files."
        )));
        return;
    }
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if truncate_text(
        &mut text,
        MAX_TEXT_SNIPPET_BYTES,
        "\n… [truncated to 512 KB]",
    ) {
        items.push(IngestItem::Notice(format!(
            "Attached '{label}' (large text file truncated to 512 KB)."
        )));
    }
    items.push(IngestItem::Attach {
        label,
        content: AttachmentContent::File(text.into()),
    });
}

fn read_pasted_images(paths: &[PathBuf], raw: String) -> Vec<IngestItem> {
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        let label = display_name(path, "Image");
        let bytes = match read_bounded(path, MAX_SINGLE_ATTACHMENT_BYTES) {
            Ok(bytes) => bytes,
            Err(ReadError::TooLarge) => return vec![IngestItem::Rejected(too_large(&label))],
            Err(_) => return vec![IngestItem::Paste(raw)],
        };
        if detect_image_mime(&bytes).is_none() {
            return vec![IngestItem::Rejected(format!(
                "'{label}' is not a valid PNG, JPEG, WebP, or GIF image."
            ))];
        }
        items.push(IngestItem::Attach {
            label,
            content: AttachmentContent::Image(bytes.into()),
        });
    }
    items
}

pub(super) fn too_large(label: &str) -> String {
    format!("'{label}' exceeds the 10 MB attachment size limit.")
}

fn read_bounded(path: &Path, max: usize) -> Result<Vec<u8>, ReadError> {
    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => ReadError::Missing,
        _ => ReadError::Io,
    })?;
    if meta.is_dir() {
        return Err(ReadError::Folder);
    }
    // Opening a pipe or device could block forever.
    if !meta.is_file() {
        return Err(ReadError::Io);
    }
    if meta.len() > max as u64 {
        return Err(ReadError::TooLarge);
    }
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    std::fs::File::open(path)
        .and_then(|file| file.take(max as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| ReadError::Io)?;
    match bytes.len() {
        0 => Err(ReadError::Empty),
        n if n > max => Err(ReadError::TooLarge),
        _ => Ok(bytes),
    }
}

fn display_name(path: &Path, fallback: &str) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| extensions.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

fn is_image_path(path: &Path) -> bool {
    has_extension(path, IMAGE_EXTENSIONS)
}

/// The image files that pasted text names, when it is nothing but paths or `file://` URIs, one
/// per line. Does not look at the disk.
#[must_use]
pub fn pasted_image_paths(text: &str) -> Option<Vec<PathBuf>> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() || lines.len() > MAX_ATTACHMENTS_PER_MESSAGE {
        return None;
    }
    lines.into_iter().map(pasted_image_path).collect()
}

fn pasted_image_path(line: &str) -> Option<PathBuf> {
    let line = line.trim_matches(['\'', '"']);
    let path = match line.strip_prefix("file://") {
        Some(rest) => percent_decode(rest.strip_prefix("localhost").unwrap_or(rest)),
        None => unescape_shell(line),
    };
    let path = PathBuf::from(path);
    (path.is_absolute() && is_image_path(&path)).then_some(path)
}

/// Undoes backslash escapes, as in `my\ photo.png`.
fn unescape_shell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' {
            chars.next().unwrap_or(c)
        } else {
            c
        });
    }
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |at: usize| bytes.get(at).and_then(|b| char::from(*b).to_digit(16));
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) = (hex(i + 1), hex(i + 2))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
