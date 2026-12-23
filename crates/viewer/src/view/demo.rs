//! Sample content for scenes and tests.

use serde_json::json;

use super::StructuredViewerState;
use crate::parser::blocks::ContentBlock;

/// Builds a rich demo `StructuredViewerState` showcasing Markdown prose, collapsed & expanded
/// code blocks, GFM table, native Mermaid flowchart, and responsive `file_diff` card.
#[must_use]
pub fn demo_viewer_state(remote_safe: bool) -> StructuredViewerState {
    let mut state = if remote_safe {
        StructuredViewerState::new_remote_safe()
    } else {
        StructuredViewerState::new()
    };

    let md = r#"# Boxxy Viewer · Native Rune Renderer

Renders **CommonMark**, *italic*, `inline_code()`, and [Boxxy Docs](https://boxxy.dev/docs) with zero GTK/Pango overhead.

> Nested blockquotes preserve structure and `LinkSafetyPolicy` rules cleanly.

1. First item with `rune-highlights` (190 languages)
2. Native `rune-mermaid` GPU diagrams

| Crate | Engine | Status |
| :--- | :---: | ---: |
| `boxxy-vte` | Rune GPU | Ready |
| `boxxy-viewer` | Rune Native | **Active** |

```rust
pub fn greet(name: &str) -> String {
    format!("Hello, {name}!")
}
```

```rust
// Long snippet (> 12 lines) auto-collapses into a 1-line bar when settled
fn line_01() {}
fn line_02() {}
fn line_03() {}
fn line_04() {}
fn line_05() {}
fn line_06() {}
fn line_07() {}
fn line_08() {}
fn line_09() {}
fn line_10() {}
fn line_11() {}
fn line_12() {}
fn line_13() {}
```

```mermaid
flowchart LR
  A[Markdown] --> B[ContentBlock AST]
  B --> C[Rune GPU El]
```
"#;

    state.set_markdown(md);

    let cell = |line: Option<u32>, kind: &str, parts: &[(bool, &str)]| {
        let spans: Vec<_> = parts
            .iter()
            .map(|(emphasized, text)| json!({ "emphasized": emphasized, "text": text }))
            .collect();
        json!({ "line_no": line, "kind": kind, "spans": spans })
    };
    let same = [(false, "pub mod parser;")];
    let old = [(false, "use "), (true, "gtk4"), (false, ";")];
    let new = [(false, "use "), (true, "rune"), (false, ";")];
    let added = [(false, "pub mod highlight;")];
    let diff = json!({
        "path": "crates/viewer/src/lib.rs",
        "language": "rust",
        "kind": "Modified",
        "stats": {
            "added_lines": 2, "removed_lines": 1, "hunk_count": 1,
            "old_total_lines": 12, "new_total_lines": 13,
        },
        "hunks": [{
            "header": "@@ -1,3 +1,4 @@",
            "old_start": 1, "old_count": 3, "new_start": 1, "new_count": 4,
            "rows": [
                { "left": cell(Some(1), "Context", &same), "right": cell(Some(1), "Context", &same) },
                { "left": cell(Some(2), "Delete", &old), "right": cell(Some(2), "Insert", &new) },
                { "left": cell(None, "Empty", &[]), "right": cell(Some(3), "Insert", &added) },
            ],
        }],
    });
    state.push_block(ContentBlock::Custom {
        schema: "file_diff".to_string(),
        raw_payload: diff.to_string(),
    });
    state
}
