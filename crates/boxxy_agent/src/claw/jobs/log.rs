//! The size-limited log of one command, always valid UTF-8.

use std::io::SeekFrom;
use tokio::fs::File;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

const HEAD_BYTES: usize = 8 * 1024 * 1024;
const TAIL_BYTES: usize = 1024 * 1024;
const RECENT_BYTES: usize = 4 * 1024;
const LAST_LINE_CHARS: usize = 200;

/// Keeps the first [`HEAD_BYTES`] and the last [`TAIL_BYTES`]. While the command runs, the end
/// may grow to twice its size, so that not every write rewrites it.
pub(super) struct CommandLog {
    file: File,
    head_limit: usize,
    tail_limit: usize,
    head_len: usize,
    tail: String,
    left_out: usize,
    /// The first bytes of a character whose rest has not arrived yet.
    partial: Vec<u8>,
}

impl CommandLog {
    pub(super) fn new(file: std::fs::File) -> Self {
        Self::with_limits(file, HEAD_BYTES, TAIL_BYTES)
    }

    pub(super) fn with_limits(file: std::fs::File, head_limit: usize, tail_limit: usize) -> Self {
        Self {
            file: File::from_std(file),
            head_limit,
            tail_limit,
            head_len: 0,
            tail: String::new(),
            left_out: 0,
            partial: Vec::new(),
        }
    }

    /// Writes `bytes` and returns them as text.
    pub(super) async fn push(&mut self, bytes: &[u8]) -> std::io::Result<String> {
        let text = decode(&mut self.partial, bytes);
        self.write(&text).await?;
        Ok(text)
    }

    async fn write(&mut self, text: &str) -> std::io::Result<()> {
        let head = if self.tail.is_empty() {
            text.floor_char_boundary(self.head_limit - self.head_len)
        } else {
            0
        };
        self.head_len += head;
        self.tail.push_str(&text[head..]);
        if self.tail.len() > self.tail_limit * 2 {
            self.file.write_all(&text.as_bytes()[..head]).await?;
            self.shorten_tail().await?;
        } else {
            self.file.write_all(text.as_bytes()).await?;
        }
        self.file.flush().await
    }

    async fn shorten_tail(&mut self) -> std::io::Result<()> {
        let cut = self
            .tail
            .ceil_char_boundary(self.tail.len() - self.tail_limit);
        self.tail.drain(..cut);
        self.left_out += cut;
        self.file.flush().await?;
        self.file
            .seek(SeekFrom::Start(self.head_len as u64))
            .await?;
        let note = format!(
            "\n\n[... {} bytes left out here to keep this log small ...]\n\n",
            self.left_out
        );
        self.file.write_all(note.as_bytes()).await?;
        self.file.write_all(self.tail.as_bytes()).await?;
        self.file.flush().await?;
        let end = self.head_len + note.len() + self.tail.len();
        self.file.set_len(end as u64).await
    }

    pub(super) async fn finish(&mut self) -> std::io::Result<()> {
        if !std::mem::take(&mut self.partial).is_empty() {
            self.write("\u{FFFD}").await?;
        }
        if self.tail.len() > self.tail_limit {
            self.shorten_tail().await?;
        }
        Ok(())
    }
}

/// Tools take a file with NUL bytes for a binary one, so these become line breaks, which also
/// suits `find -print0`.
fn decode(partial: &mut Vec<u8>, bytes: &[u8]) -> String {
    partial.extend_from_slice(bytes);
    let mut text = String::with_capacity(partial.len());
    let mut rest = partial.as_slice();
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                text.push_str(valid);
                rest = &[];
                break;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                text.push_str(&String::from_utf8_lossy(valid));
                rest = after;
                let Some(broken) = e.error_len() else { break };
                text.push('\u{FFFD}');
                rest = &rest[broken..];
            }
        }
    }
    *partial = rest.to_vec();
    if text.contains('\0') {
        text = text.replace('\0', "\n");
    }
    text
}

pub(super) fn keep_recent(recent: &mut String, text: &str) {
    recent.push_str(&text[text.ceil_char_boundary(text.len().saturating_sub(RECENT_BYTES))..]);
    let cut = recent.ceil_char_boundary(recent.len().saturating_sub(RECENT_BYTES));
    recent.drain(..cut);
}

/// A progress bar redraws its line after `\r`, so that starts a line too.
pub(super) fn last_line(recent: &str) -> String {
    recent
        .rsplit(['\n', '\r'])
        .map(without_escapes)
        .find(|line| !line.trim().is_empty())
        .map_or_default(|line| line.trim().chars().take(LAST_LINE_CHARS).collect())
}

fn without_escapes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if !c.is_control() || c == '\t' {
                out.push(c);
            }
            continue;
        }
        match chars.next() {
            Some('[') => {
                chars.find(|c| ('@'..='~').contains(c));
            }
            // A title or link, up to BEL or `ESC \`.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}
