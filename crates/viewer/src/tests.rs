use super::*;
use boxxy_themes::{boxxy_tokens, build_boxxy_kit};
use rune::{Env, Runtime};
use std::sync::Arc;

#[test]
fn ast_and_highlight_caches_hit_by_exact_key() {
    let md = "# Hello\n\nSome **bold** text.";
    let a = get_or_parse_markdown(md);
    let b = get_or_parse_markdown(md);
    assert!(Arc::ptr_eq(&a, &b));

    let code = "fn main() { println!(\"hi\"); }";
    let h1 = get_or_highlight_code("rust", code, true);
    let h2 = get_or_highlight_code("rust", code, true);
    assert!(Arc::ptr_eq(&h1, &h2));
    assert!(!h1.spans.is_empty());
}

#[test]
fn shell_language_renders_clean_monochrome() {
    assert!(is_shell_language("bash"));
    assert!(is_shell_language("zsh title=\"run.sh\""));
    assert!(!is_shell_language("rust"));

    let hl = compute_highlighted_code("bash", "echo $HOME && ls -la", true);
    assert!(hl.spans.is_empty());
}

#[test]
fn streaming_markdown_balances_unclosed_inline_tags() {
    let blocks = parse_markdown("Hello **streaming *bold italic");
    assert_eq!(blocks.len(), 1);
    if let ContentBlock::Paragraph(m) = &blocks[0] {
        assert!(m.contains("Hello"));
    } else {
        panic!("expected paragraph");
    }
}

#[test]
fn gallery_coalescing_merges_consecutive_images() {
    let md = "![One](/tmp/one.png)\n\n![Two](/tmp/two.png)";
    let blocks = parse_markdown(md);
    assert_eq!(blocks.len(), 1);
    match &blocks[0] {
        ContentBlock::ImageGallery { items } => assert_eq!(items.len(), 2),
        other => panic!("expected ImageGallery, got {other:?}"),
    }
}

#[test]
fn remote_https_only_policy_sanitizes_links_and_images() {
    assert!(is_allowed_link(
        "https://boxxy.dev/docs",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));
    assert!(!is_allowed_link(
        "http://example.com",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));
    assert!(!is_allowed_link(
        "file:///etc/passwd",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));
    assert!(!is_allowed_link(
        "/etc/passwd",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));

    assert!(is_allowed_media_url(
        "https://boxxy.dev/banner.png",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));
    assert!(is_allowed_media_url(
        "https://cdn.boxxy.dev/a.webp",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));
    assert!(is_allowed_media_url(
        "https://qfwhesnmixgmczkdnvsu.supabase.co/storage/v1/object/public/x.png",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));
    assert!(!is_allowed_media_url(
        "https://evil.example.com/tracker.png",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));
    assert!(!is_allowed_media_url(
        "https://boxxy.dev/clip.mp4",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));
    assert!(!is_allowed_media_url(
        "/local/image.png",
        LinkSafetyPolicy::RemoteHttpsOnly
    ));
}

#[test]
fn disk_cache_blob_roundtrips() {
    let rgba = vec![96u8; 8 * 6 * 4];
    let blob = encode_disk_cache_blob(&rgba, 8, 6, 1920, 1080).expect("encode blob");
    let decoded = decode_disk_cache_blob(&blob).expect("decode blob");
    assert_eq!(decoded.thumb_width, 8);
    assert_eq!(decoded.thumb_height, 6);
    assert_eq!(decoded.original_width, 1920);
    assert_eq!(decoded.original_height, 1080);
    assert_eq!(decoded.rgba_bytes, rgba);
}

#[test]
fn stream_code_lexer_appends_incrementally() {
    let mut lexer = StreamCodeLexer::new("rust", true, "fn a() {}\n");
    lexer.append("let x = 42;\n");
    let spans = lexer.line_spans(1);
    assert!(!spans.is_empty());
}

#[test]
fn table_tsv_export_strips_inline_markup() {
    let headers = vec!["<b>Name</b>".to_string(), "<tt>Status</tt>".to_string()];
    let rows = vec![vec![
        TableCell::new("<i>Alpha</i>".to_string(), vec![]),
        TableCell::new("OK &amp; Ready".to_string(), vec![]),
    ]];
    let tsv = view::table::format_table_tsv(&headers, &rows);
    assert_eq!(tsv, "Name\tStatus\nAlpha\tOK & Ready\n");
}

struct Harness {
    viewer: StructuredViewerState,
    width: f32,
    effects: Vec<ViewerEffect>,
}

fn show(viewer: StructuredViewerState, width: f32) -> Runtime<Harness> {
    let mut rt = Runtime::new(
        Harness {
            viewer,
            width,
            effects: Vec::new(),
        },
        |s: &Harness, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            structured_viewer_view(&s.viewer, s.width, &kit, |st: &mut Harness, act, _| {
                st.effects.extend(st.viewer.apply_action(act));
            })
        },
        (width + 40.0, 2400.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    rt.frame(0.0);
    rt
}

fn rect(rt: &Runtime<Harness>, key: &str) -> [f32; 4] {
    let found = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no element {key}")).rect
}

fn shows(rt: &Runtime<Harness>, words: &str) -> bool {
    let has = |t: &String| t.contains(words);
    rt.elements()
        .iter()
        .any(|e| e.text.as_ref().is_some_and(has))
}

fn press(rt: &mut Runtime<Harness>, key: &str) {
    assert!(rt.find(key).is_some(), "no element {key}");
    rt.click(key);
    rt.frame(1.0 / 60.0);
}

#[test]
fn diff_card_switches_between_split_and_compact_at_460pt() {
    let viewer = demo_viewer_state(false);
    let at = viewer.blocks.len() - 1;
    let (split, compact) = (
        format!("diff-body-{at}-split"),
        format!("diff-body-{at}-compact"),
    );

    let mut wide = show(viewer.clone(), 640.0);
    assert!(wide.find(&split).is_some());
    press(&mut wide, &format!("diff-mode-{at}"));
    assert!(wide.find(&compact).is_some());

    let mut narrow = show(viewer, 380.0);
    assert!(narrow.find(&compact).is_some());
    let panel = format!("diff-drawer-panel-{at}");
    assert!(narrow.find(&panel).is_none());
    press(&mut narrow, &format!("diff-drawer-{at}"));
    let [_, _, w, h] = rect(&narrow, &panel);
    assert!(w > 200.0 && h > 60.0, "{w}x{h}");
    press(&mut narrow, &format!("diff-expand-{at}"));
    assert!(narrow.find(&compact).is_none());
}

fn diff_block(schema: &str, kind: &str, added: usize) -> ContentBlock {
    let rows: Vec<_> = (1..=added)
        .map(|n| {
            serde_json::json!({
                "left": { "line_no": null, "kind": "Empty", "spans": [] },
                "right": { "line_no": n, "kind": "Insert",
                    "spans": [{ "emphasized": false, "text": format!("line {n}") }] },
            })
        })
        .collect();
    let hunks = if added == 0 {
        serde_json::json!([])
    } else {
        serde_json::json!([{
            "header": "@@", "old_start": 0, "old_count": 0, "new_start": 1,
            "new_count": added, "rows": rows,
        }])
    };
    ContentBlock::Custom {
        schema: schema.into(),
        raw_payload: serde_json::json!({
            "path": "a.txt", "language": "text", "kind": kind, "hunks": hunks,
            "stats": { "added_lines": added, "removed_lines": 0, "hunk_count": 1,
                "old_total_lines": 0, "new_total_lines": added },
        })
        .to_string(),
    }
}

#[test]
fn diffs_start_open_or_closed_by_their_size_and_kind() {
    for (schema, added, open) in [
        ("file_diff", 13, true),
        ("file_diff_compact", 12, true),
        ("file_diff_compact", 13, false),
        ("file_diff_collapsed", 1, false),
    ] {
        let mut viewer = StructuredViewerState::new();
        viewer.set_blocks(vec![diff_block(schema, "Created", added)]);
        let rt = show(viewer, 640.0);
        assert_eq!(
            rt.find("diff-body-0-created").is_some(),
            open,
            "{schema} {added}"
        );
        assert!(rt.find("diff-mode-0").is_none());
    }
    for (kind, words) in [
        ("Binary", "Binary or non-text file detected"),
        ("Unchanged", "No textual changes"),
    ] {
        let mut viewer = StructuredViewerState::new();
        viewer.set_blocks(vec![diff_block("file_diff", kind, 0)]);
        let rt = show(viewer, 640.0);
        assert!(shows(&rt, words), "{kind}");
        assert!(rt.find("diff-copy-0").is_none());
    }
}

#[test]
fn hunks_are_colored_across_lines() {
    let line = |text: &str| {
        serde_json::json!({ "line_no": 1, "kind": "Context",
            "spans": [{ "emphasized": false, "text": text }] })
    };
    let rows: Vec<_> = ["/* one", "two */", "let a = 1;"]
        .iter()
        .map(|t| serde_json::json!({ "left": line(t), "right": line(t) }))
        .collect();
    let payload = serde_json::from_value(serde_json::json!({
        "path": "a.rs", "language": "rust", "kind": "Modified",
        "stats": { "added_lines": 0, "removed_lines": 0, "hunk_count": 1,
            "old_total_lines": 3, "new_total_lines": 3 },
        "hunks": [{ "header": "@@", "old_start": 1, "old_count": 3, "new_start": 1,
            "new_count": 3, "rows": rows }],
    }))
    .expect("payload");
    let diff = prepare_from_payload(payload, true);
    let lines = &diff.hunks[0].right_lines;
    let color = |i: usize| lines[i].syntax_spans.first().map(|s| (s.r, s.g, s.b));
    assert!(color(0).is_some());
    assert_eq!(color(0), color(1), "the comment goes on");
    assert_ne!(color(1), color(2));
    for line in lines {
        assert!(
            line.syntax_spans
                .iter()
                .all(|s| s.end_byte as usize <= line.text.len())
        );
    }
}

#[test]
fn nested_code_toggles_alone() {
    let code = |name: &str| {
        let lines: String = (0..14).map(|i| format!("  {name}{i}\n")).collect();
        format!("  ```text\n{lines}  ```\n")
    };
    let md = format!(
        "1. first\n\n{}\n2. second\n\n{}\n\n> quote\n>\n> ```text\n{}> ```\n",
        code("a").replace("  ", "   "),
        code("b").replace("  ", "   "),
        (0..14).map(|i| format!("> c{i}\n")).collect::<String>(),
    );
    let mut viewer = StructuredViewerState::new();
    viewer.set_markdown(&md);
    let mut rt = show(viewer, 640.0);
    let (a, b, c) = ("code-toggle-0.0.1", "code-toggle-0.1.1", "code-toggle-1.1");
    let open = |rt: &Runtime<Harness>, key: &str| rt.find(&key.replace("toggle", "body")).is_some();
    assert!(!open(&rt, a) && !open(&rt, b) && !open(&rt, c));
    press(&mut rt, b);
    assert!(!open(&rt, a) && open(&rt, b) && !open(&rt, c));
    press(&mut rt, c);
    assert!(!open(&rt, a) && open(&rt, b) && open(&rt, c));
    press(&mut rt, b);
    assert!(!open(&rt, a) && !open(&rt, b) && open(&rt, c));
}

#[test]
fn copying_shows_a_tick_for_a_moment() {
    let mut viewer = StructuredViewerState::new();
    viewer.set_markdown("```text\nhello\n```\n\n| a |\n|---|\n| b |\n");
    let mut rt = show(viewer, 640.0);
    press(&mut rt, "code-copy-0");
    press(&mut rt, "table-copy-1");
    assert_eq!(
        rt.state.effects,
        [
            ViewerEffect::Copy("hello\n".into()),
            ViewerEffect::Copy("a\nb\n".into()),
        ]
    );
    let mut viewer = rt.state.viewer.clone();
    assert_eq!(viewer.copied, Some(BlockId::root(1)));
    assert!(!viewer.tick(10.0));
    assert_eq!(viewer.next_due(), Some(11.5));
    assert!(viewer.tick(11.5));
    assert_eq!((viewer.copied.clone(), viewer.next_due()), (None, None));
}

#[test]
fn effects_obey_the_safety_policy() {
    let item = |url: &str| GalleryItem {
        url: url.into(),
        title: String::new(),
        alt: String::new(),
        caption: None,
    };
    let local = || {
        [
            ViewerAction::OpenLink("file:///etc/passwd".into()),
            ViewerAction::OpenMedia("/etc/passwd.png".into()),
            ViewerAction::OpenImages {
                items: vec![item("https://boxxy.dev/a.png"), item("/tmp/a.png")],
                index: 0,
            },
            ViewerAction::OpenMediaMenu {
                item: item("/tmp/a.png"),
                at: [0, 0],
            },
        ]
    };
    for action in local() {
        assert!(
            StructuredViewerState::new_remote_safe()
                .apply_action(action.clone())
                .is_none()
        );
        assert!(StructuredViewerState::new().apply_action(action).is_some());
    }
}

const STREAMS: &[&str] = &[
    "# Title\n\nSome *text* with `code`\nand more.\n\nSetext\n===\n\nDone.\n",
    "Para\n- a\n- b\n\n  more b\n\n- c\n\n1. x\n2. y\n\n   ```rust\n   fn a() {}\n\n   ```\n3. z\n\nEnd\n",
    "Intro\n\n```rust\nfn main() {}\n\n# not a title\n```\nAfter\n\n    indented\n\n    code\n\nEnd é🦀 ü\n",
    "| a | b |\n|---|:-:|\n| 1 | 2 |\n| 3 | 4 |\n\nText\n\n> quote\n> more\nlazy\n\n> two\n",
    "One\n\n---\n\nTwo\n---\nThree\n\n***\n\nFour\n",
    "---\na: b\n---\n\nText\n\nMore\n",
    "See [link] here.\n\nNext [^1] one.\n\n[link]: https://boxxy.dev\n\n[^1]: note\n",
    "Before\n\n<div>\n\n**bold**\n\n</div>\n\nAfter <b>x</b>\n",
    "![A](/a.png)\n\n![B](/b.png)\n\nText\n\n- ![C](/c.png)\n- ![D](/d.png)\n",
    "Term\n: Definition\n\nOther\n\n: Late\n\nEnd\n",
    "- [ ] todo\n- [x] done\n\n* other\n\n+ third\n\n1) p\n\n1. q\n",
    "Windows\r\n\r\nlines\r\n\r\n- a\r\n- b\r\n\r\nend\r\n",
    "A **bold\n\nstill** b\n\n$$\nx\n\ny\n$$\n\n~~a~~ ||s|| \\\nb\n\nEnd\n",
];

#[test]
fn streaming_matches_a_full_parse_at_every_split() {
    for text in STREAMS {
        let mut growing = StructuredViewerState::new();
        let mut from = 0;
        for (at, _) in text.char_indices().chain([(text.len(), ' ')]) {
            // One piece, split here.
            let mut viewer = StructuredViewerState::new();
            viewer.append_markdown_stream(&text[..at]);
            assert_eq!(
                *viewer.blocks,
                parse_markdown(&text[..at]),
                "{:?}",
                &text[..at]
            );
            viewer.append_markdown_stream(&text[at..]);
            assert_eq!(*viewer.blocks, parse_markdown(text), "{text:?} at {at}");
            // One character after the other.
            growing.append_markdown_stream(&text[from..at]);
            from = at;
            assert_eq!(
                *growing.blocks,
                parse_markdown(&text[..at]),
                "{:?}",
                &text[..at]
            );
        }
    }
}

#[test]
fn a_stream_parses_only_its_tail() {
    let mut viewer = StructuredViewerState::new();
    let text: String = (0..50).map(|i| format!("Paragraph {i}\n\n")).collect();
    for at in 0..text.len() {
        viewer.set_streaming_markdown(&text[..=at]);
    }
    assert!(viewer.settled_blocks() >= 48);
    assert_eq!(*viewer.blocks, parse_markdown(&text));
    // Text that does not continue starts over.
    viewer.set_streaming_markdown("Other");
    assert_eq!((viewer.blocks.len(), viewer.settled_blocks()), (1, 0));
}

#[test]
fn inline_decode_drops_disallowed_links_in_remote_safe_mode() {
    let kit = build_boxxy_kit("boxxy-dark", false, None, true);
    let tok = boxxy_tokens(&kit);
    let markup =
        "<a href=\"file:///etc/passwd\">secret</a> and <a href=\"https://boxxy.dev\">ok</a>";
    let decoded = decode_inline_markup(markup, &tok, LinkSafetyPolicy::RemoteHttpsOnly);
    assert_eq!(decoded.plain, "secret and ok");
    assert_eq!(decoded.links.len(), 1);
    assert_eq!(decoded.links[0].id, "https://boxxy.dev");
}

#[test]
fn a_diagram_names_the_lines_it_leaves_out() {
    let viewer = |lines: &str, streaming: bool| {
        let mut state = StructuredViewerState::new();
        state.set_markdown(&format!(
            "```mermaid\nflowchart LR\n  A --> B\n{lines}```\n"
        ));
        state.is_streaming = streaming;
        show(state, 600.0)
    };
    assert!(!shows(&viewer("", false), "could not be read"));

    let bad = "  ??? one\n";
    let rt = viewer(bad, false);
    assert!(shows(&rt, "1 line could not be read"));
    assert!(shows(&rt, "Line 3: ??? one"));
    assert!(!shows(&viewer(bad, true), "could not be read"));

    let rt = viewer(&bad.repeat(5), false);
    assert!(shows(&rt, "5 lines could not be read"));
    assert!(shows(&rt, "and 2 more"));
}
