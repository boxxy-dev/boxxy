use crate::engine::event::{Event, EventListener};
use crate::engine::term::Term;

/// Maximum depth of the `OSC 22` mouse pointer shape stack (Kitty spec mandates >= 16).
pub(crate) const POINTER_SHAPE_STACK_MAX_DEPTH: usize = 32;

/// Maps any of the 30 standard CSS cursor names mandated by the Kitty Pointer Shapes
/// specification — as well as legacy X11 `cursorfont.h` aliases — to its canonical
/// CSS `&'static str` name accepted by GDK4 / Wayland `cursor-shape-v1`.
pub(crate) fn canonical_pointer_shape(raw: &str) -> Option<&'static str> {
    match raw.trim() {
        // 30 mandatory CSS pointer shapes (Kitty Pointer Shapes spec)
        "alias" => Some("alias"),
        "cell" => Some("cell"),
        "copy" => Some("copy"),
        "crosshair" => Some("crosshair"),
        "default" => Some("default"),
        "e-resize" => Some("e-resize"),
        "ew-resize" => Some("ew-resize"),
        "grab" => Some("grab"),
        "grabbing" => Some("grabbing"),
        "help" => Some("help"),
        "move" => Some("move"),
        "n-resize" => Some("n-resize"),
        "ne-resize" => Some("ne-resize"),
        "nesw-resize" => Some("nesw-resize"),
        "no-drop" => Some("no-drop"),
        "not-allowed" => Some("not-allowed"),
        "ns-resize" => Some("ns-resize"),
        "nw-resize" => Some("nw-resize"),
        "nwse-resize" => Some("nwse-resize"),
        "pointer" => Some("pointer"),
        "progress" => Some("progress"),
        "s-resize" => Some("s-resize"),
        "se-resize" => Some("se-resize"),
        "sw-resize" => Some("sw-resize"),
        "text" => Some("text"),
        "vertical-text" => Some("vertical-text"),
        "w-resize" => Some("w-resize"),
        "wait" => Some("wait"),
        "zoom-in" => Some("zoom-in"),
        "zoom-out" => Some("zoom-out"),

        // Legacy X11 / xterm aliases mapped to canonical CSS names
        "xterm" | "ibeam" => Some("text"),
        "left_ptr" | "arrow" | "top_left_arrow" | "right_ptr" => Some("default"),
        "hand" | "hand1" | "hand2" | "pointing_hand" => Some("pointer"),
        "watch" => Some("wait"),
        "left_ptr_watch" | "half-busy" => Some("progress"),
        "fleur" | "size_all" | "dnd-move" => Some("move"),
        "sb_h_double_arrow" | "split_h" | "size_hor" | "h_double_arrow" | "col-resize" => {
            Some("ew-resize")
        }
        "sb_v_double_arrow" | "split_v" | "size_ver" | "v_double_arrow" | "row-resize" => {
            Some("ns-resize")
        }
        "top_side" => Some("n-resize"),
        "bottom_side" => Some("s-resize"),
        "left_side" => Some("w-resize"),
        "right_side" => Some("e-resize"),
        "top_left_corner" => Some("nw-resize"),
        "top_right_corner" => Some("ne-resize"),
        "bottom_left_corner" => Some("sw-resize"),
        "bottom_right_corner" => Some("se-resize"),
        "size_fdiag" | "bd_double_arrow" => Some("nwse-resize"),
        "size_bdiag" | "fd_double_arrow" => Some("nesw-resize"),
        "crossed_circle" | "forbidden" | "circle" | "pirate" => Some("not-allowed"),
        "dnd-no-drop" | "dnd-none" => Some("no-drop"),
        "dnd-copy" => Some("copy"),
        "dnd-link" => Some("alias"),
        "question_arrow" | "whats_this" => Some("help"),
        "plus" | "tcross" => Some("crosshair"),
        "openhand" => Some("grab"),
        "closedhand" => Some("grabbing"),
        _ => None,
    }
}

impl<T: EventListener> Term<T> {
    /// Handles Kitty's `OSC 22 ; <op><names> ST` mouse pointer shape protocol:
    /// - empty or `=`: clear the active screen's pointer shape stack (reset to default)
    /// - `[=]name1,name2`: set top of stack (or push if empty) to first supported shape
    /// - `>name1,name2`: push all supported shapes onto the active stack (evicting oldest if full)
    /// - `<`: pop top shape off the active stack
    /// - `?name1,name2`: query `__current__`, `__default__`, `__grabbed__`, or `1`/`0` support
    pub(super) fn handle_osc_22(&mut self, payload: &[u8], terminator: &str) {
        let Ok(raw) = std::str::from_utf8(payload) else {
            return;
        };

        if let Some(query) = raw.strip_prefix('?') {
            if query.is_empty() {
                return;
            }
            let mut reply = String::with_capacity(query.len() + 10);
            reply.push_str("\x1b]22;");
            for (idx, item) in query.split(',').enumerate() {
                if idx > 0 {
                    reply.push(',');
                }
                match item {
                    "__current__" => {
                        reply.push_str(self.pointer_shape_stack.last().copied().unwrap_or("0"));
                    }
                    "__default__" => reply.push_str("text"),
                    "__grabbed__" => reply.push_str("default"),
                    other => {
                        reply.push(if canonical_pointer_shape(other).is_some() {
                            '1'
                        } else {
                            '0'
                        });
                    }
                }
            }
            reply.push_str(terminator);
            self.event_proxy.send_event(Event::PtyWrite(reply));
            return;
        }

        let prev_top = self.pointer_shape_stack.last().copied();

        if raw.is_empty() || raw == "=" {
            self.pointer_shape_stack.clear();
        } else if let Some(push_list) = raw.strip_prefix('>') {
            for name in push_list.split(',').filter(|s| !s.is_empty()) {
                if let Some(shape) = canonical_pointer_shape(name) {
                    if self.pointer_shape_stack.len() >= POINTER_SHAPE_STACK_MAX_DEPTH {
                        self.pointer_shape_stack.remove(0);
                    }
                    self.pointer_shape_stack.push(shape);
                }
            }
        } else if raw.starts_with('<') {
            self.pointer_shape_stack.pop();
        } else {
            let set_list = raw.strip_prefix('=').unwrap_or(raw);
            if let Some(shape) = set_list.split(',').find_map(canonical_pointer_shape) {
                if let Some(top) = self.pointer_shape_stack.last_mut() {
                    *top = shape;
                } else {
                    self.pointer_shape_stack.push(shape);
                }
            }
        }

        if self.pointer_shape_stack.last().copied() != prev_top {
            self.event_proxy.send_event(Event::MouseCursorDirty);
        }
    }
}
