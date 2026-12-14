use crate::engine::term::ClipboardType;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

/// Sets text on `cb` using explicit `text/plain;charset=utf-8` + `text/plain` byte
/// providers alongside `GString` (`gchararray`), matching Ghostty's GTK runtime so
/// UTF-8 is advertised first to external Wayland/X11 clients while preserving fast
/// local `GValue` (`GString`) reads inside GTK4.
pub(crate) fn set_clipboard_text_utf8(cb: &gdk::Clipboard, text: &str) {
    if text.is_empty() {
        let _ = cb.set_content(None::<&gdk::ContentProvider>);
        return;
    }
    let bytes = glib::Bytes::from(text.as_bytes());
    let providers = [
        gdk::ContentProvider::for_value(&text.to_value()),
        gdk::ContentProvider::for_bytes("text/plain;charset=utf-8", &bytes),
        gdk::ContentProvider::for_bytes("text/plain", &bytes),
    ];
    let union_provider = gdk::ContentProvider::new_union(&providers);
    if cb.set_content(Some(&union_provider)).is_err() {
        cb.set_text(text);
    }
}

/// Returns `true` when `formats` advertises a non-empty external/local offer.
#[inline]
pub(crate) fn clipboard_formats_non_empty(formats: &gdk::ContentFormats) -> bool {
    !formats.types().is_empty() || !formats.mime_types().is_empty()
}

/// Returns `true` when `cb` currently advertises a text representation (`GString`
/// or a text-like MIME type), matching Ghostty's synchronous pre-paste format check.
pub(crate) fn clipboard_has_text_format(cb: &gdk::Clipboard) -> bool {
    let formats = cb.formats();
    if formats.contains_type(glib::types::Type::STRING) {
        return true;
    }
    formats.mime_types().iter().any(|m| is_text_like_mime(m.as_str()))
}

#[inline]
fn is_text_like_mime(mime: &str) -> bool {
    let base = mime.split(';').next().unwrap_or(mime).trim();
    base.starts_with("text/")
        || matches!(
            base,
            "UTF8_STRING"
                | "STRING"
                | "TEXT"
                | "COMPOUND_TEXT"
                | "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/x-sh"
                | "application/x-shellscript"
                | "application/toml"
                | "application/yaml"
                | "application/x-yaml"
        )
}

/// Reads text from `cb`, falling back to any advertised text-like MIME stream when
/// `read_text_future()` returns `None` or fails on custom MIME types, and falling
/// back to `osc52_fallback` only when a Wayland compositor rejected an asynchronous
/// OSC 52 write (leaving `cb.formats()` completely empty).
pub(crate) async fn read_clipboard_text_resilient(
    cb: &gdk::Clipboard,
    osc52_fallback: Option<String>,
) -> Option<String> {
    match cb.read_text_future().await {
        Ok(Some(text)) if !text.is_empty() => return Some(text.to_string()),
        Ok(_) => {}
        Err(err) => {
            log::debug!(
                "Terminal clipboard read_text_future failed (local={}, formats={}): {}",
                cb.is_local(),
                cb.formats().to_str(),
                err
            );
        }
    }

    // Secondary path: if an external client advertised a text-like MIME without
    // standard `text/plain` (e.g. `application/json` or `text/markdown`), stream it.
    let candidate_mimes: Vec<String> = cb
        .formats()
        .mime_types()
        .iter()
        .filter(|m| is_text_like_mime(m.as_str()))
        .map(|m| m.to_string())
        .collect();

    if !candidate_mimes.is_empty() {
        let mime_refs: Vec<&str> = candidate_mimes.iter().map(String::as_str).collect();
        if let Ok((stream, _chosen_mime)) =
            cb.read_future(&mime_refs, glib::Priority::DEFAULT).await
            && let Some(text) = read_utf8_stream_bounded(&stream, 16 * 1024 * 1024).await
            && !text.is_empty()
        {
            return Some(text);
        }
    }

    // Tertiary path: on Wayland (KWin/Mutter), an async OSC 52 `set_content` without
    // an active seat input serial is cancelled by the compositor, leaving `GdkClipboard`
    // with empty `formats()` even when the TUI only copied via OSC 52 (e.g. over SSH).
    if !cb.is_local() && !clipboard_formats_non_empty(&cb.formats()) {
        return osc52_fallback.filter(|s| !s.is_empty());
    }

    None
}

async fn read_utf8_stream_bounded(
    stream: &gtk4::gio::InputStream,
    max_bytes: usize,
) -> Option<String> {
    const CHUNK: usize = 64 * 1024;
    let mut buf = Vec::new();
    loop {
        let remaining = max_bytes.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let bytes = stream
            .read_bytes_future(remaining.min(CHUNK), glib::Priority::DEFAULT)
            .await
            .ok()?;
        if bytes.is_empty() {
            break;
        }
        buf.extend_from_slice(&bytes);
    }
    let _ = stream.close_future(glib::Priority::DEFAULT).await;
    String::from_utf8(buf).ok()
}

impl super::TerminalWidget {
    pub(crate) fn bind_clipboard_observer(&self, widget: &crate::terminal::TerminalWidget) {
        let cb = widget.clipboard();
        let obj_weak = widget.downgrade();
        let id = cb.connect_changed(move |clipboard| {
            // Whenever a real external clipboard offer arrives (non-local with
            // non-empty formats), drop any stashed OSC 52 fallback so we never
            // resurrect stale TUI text over newer external copies.
            if !clipboard.is_local()
                && clipboard_formats_non_empty(&clipboard.formats())
                && let Some(w) = obj_weak.upgrade()
            {
                w.imp().osc52_clipboard_fallback.replace(None);
            }
        });
        self.clipboard_changed_handler.replace(Some((cb, id)));
    }

    pub(crate) fn unbind_clipboard_observer(&self) {
        if let Some((cb, id)) = self.clipboard_changed_handler.borrow_mut().take() {
            cb.disconnect(id);
        }
    }

    /// Handles `Event::ClipboardStore` (OSC 52, async `Msg::CopySelection`, Vi yank)
    /// without clobbering a concurrent external Wayland clipboard owner (`wl-copy`)
    /// when GTK lacks an active seat input serial.
    pub(crate) fn handle_clipboard_store(
        &self,
        widget: &crate::terminal::TerminalWidget,
        ty: ClipboardType,
        text: String,
    ) {
        if text.is_empty() {
            self.last_osc52_text.replace(None);
            if ty == ClipboardType::Clipboard {
                self.osc52_clipboard_fallback.replace(None);
            }
        } else {
            self.last_osc52_text.replace(Some(text.clone()));
            if ty == ClipboardType::Clipboard {
                self.osc52_clipboard_fallback.replace(Some(text.clone()));
            }
        }

        let cb = if ty == ClipboardType::Selection {
            widget.display().primary_clipboard()
        } else {
            widget.clipboard()
        };

        // On Wayland, calling `GdkClipboard::set_content` asynchronously from the PTY
        // event loop when an external owner (such as a TUI's `wl-copy` via
        // `zwlr_data_control` / `ext_data_control`) holds the selection—or when this
        // window is unfocused—causes the compositor to immediately cancel GDK's
        // `wl_data_source` and emit a transient `wl_data_device.selection(NULL)`,
        // wiping `GdkWaylandClipboard`'s cached offer so subsequent `Ctrl+Shift+V` /
        // menu `Paste` reads fail with "No compatible transfer format found".
        //
        // Avoid the destructive race when an external owner already holds `cb`:
        // 1. If the window is unfocused, Wayland will unconditionally reject the
        //    seat-bound claim anyway; keep `osc52_clipboard_fallback` and skip.
        // 2. Otherwise read the current external text first and only claim `cb` if
        //    the external clipboard does not already hold `text` (so local TUIs like
        //    OpenCode that pair `wl-copy` + OSC 52 become a safe no-op, while remote
        //    SSH OSC 52 copies still attempt to update the system clipboard).
        let is_wayland = widget.display().backend().is_wayland();
        if is_wayland && !cb.is_local() && clipboard_formats_non_empty(&cb.formats()) {
            let window_is_active = widget
                .root()
                .and_then(|r| r.downcast::<gtk4::Window>().ok())
                .is_some_and(|w| w.is_active());
            if !window_is_active {
                return;
            }

            let cb_clone = cb.clone();
            glib::spawn_future_local(async move {
                if let Ok(Some(existing)) = cb_clone.read_text_future().await
                    && existing.as_str() == text
                {
                    return;
                }
                set_clipboard_text_utf8(&cb_clone, &text);
            });
            return;
        }

        set_clipboard_text_utf8(&cb, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_like_mime_recognizes_standard_and_structured_text_types() {
        assert!(is_text_like_mime("text/plain"));
        assert!(is_text_like_mime("text/plain;charset=utf-8"));
        assert!(is_text_like_mime("text/markdown; charset=UTF-8"));
        assert!(is_text_like_mime("UTF8_STRING"));
        assert!(is_text_like_mime("application/json"));
        assert!(is_text_like_mime("application/x-shellscript"));
        assert!(!is_text_like_mime("image/png"));
        assert!(!is_text_like_mime("application/octet-stream"));
    }
}
