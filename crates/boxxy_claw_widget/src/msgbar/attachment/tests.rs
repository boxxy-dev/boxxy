use std::path::{Path, PathBuf};

use rune::{ClipboardContent, ClipboardImage, Key, KeyEvent, Mods, TextEdit};

use super::ingest::{IngestBatch, IngestItem, IngestRequest, IngestSource, pasted_image_paths};
use super::tokens::{compact_filename, fence_for, preview};
use super::{
    AttachmentContent, AttachmentManager, MAX_ATTACHMENTS_PER_MESSAGE, MAX_SINGLE_ATTACHMENT_BYTES,
    MAX_TEXT_SNIPPET_BYTES, detect_image_mime,
};
use crate::msgbar::{MsgBarState, PasteOutcome};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

fn image(tail: &str) -> AttachmentContent {
    AttachmentContent::Image([PNG, tail.as_bytes()].concat().into())
}

fn press(edit: &mut TextEdit, key: Key) {
    let mods = Mods::NONE;
    edit.key(&KeyEvent { key, mods }, None);
}

fn file(text: &str) -> AttachmentContent {
    AttachmentContent::File(text.into())
}

fn read(source: IngestSource, paths: &[&Path], root: Option<&Path>) -> Vec<IngestItem> {
    IngestRequest {
        id: 1,
        source,
        paths: paths.iter().map(|p| p.to_path_buf()).collect(),
        mention_root: root.map(Path::to_path_buf),
    }
    .run()
    .items
}

fn rejection(items: &[IngestItem]) -> &str {
    match items {
        [IngestItem::Rejected(reason)] => reason,
        other => panic!("expected one rejection, got {other:?}"),
    }
}

#[test]
fn payload_keeps_tokens_in_place_and_appends_text() {
    let mut edit = TextEdit::new("");
    let mut mgr = AttachmentManager::new();
    edit.insert("Compare");
    mgr.attach(&mut edit, "b.png", image("b")).unwrap();
    edit.insert("with");
    mgr.attach(&mut edit, "main.rs", file("```\nx\n```"))
        .unwrap();
    mgr.attach(&mut edit, "", image("paste")).unwrap();
    mgr.attach(&mut edit, "b.png", image("b")).unwrap();
    let text = "Compare [Image 1 · b.png] with [File 1 · main.rs] [Image 2] [Image 1 · b.png] ";
    assert_eq!(edit.text, text);

    let payload = mgr.build_payload(&edit);
    assert_eq!(
        payload.text,
        format!(
            "{text}\n\n--- ATTACHMENTS ---\n\n**[File 1 · main.rs]**\n````text\n```\nx\n```\n````"
        )
    );
    let meta: Vec<_> = payload
        .image_meta
        .iter()
        .map(|m| (m.token.as_str(), m.label.as_str()))
        .collect();
    assert_eq!(
        meta,
        [
            ("[Image 1 · b.png]", "b.png"),
            ("[Image 2]", "Pasted Image")
        ]
    );
    assert_eq!(payload.images.len(), 2);
}

#[test]
fn deleting_a_pill_detaches_and_undo_attaches_again() {
    let mut edit = TextEdit::new("");
    let mut mgr = AttachmentManager::new();
    mgr.attach(&mut edit, "a.png", image("a")).unwrap();
    assert_eq!(mgr.attached(&edit).len(), 1);
    let range = edit.pills().next().unwrap().0;
    edit.set_selection(range.start, range.end);
    press(&mut edit, Key::Backspace);
    assert!(mgr.attached(&edit).is_empty());
    assert!(mgr.build_payload(&edit).images.is_empty());

    // Its number is not used again, or undo would show two of them.
    mgr.attach(&mut edit, "b.png", image("b")).unwrap();
    assert!(edit.text.contains("[Image 2 · b.png]"));
    edit.undo();
    edit.undo();
    assert_eq!(edit.text, "[Image 1 · a.png] ");
    assert_eq!(mgr.build_payload(&edit).images.len(), 1);
}

#[test]
fn limits_count_only_what_is_attached() {
    let mut edit = TextEdit::new("");
    let mut mgr = AttachmentManager::new();
    for i in 0..MAX_ATTACHMENTS_PER_MESSAGE {
        mgr.attach(&mut edit, "f", image(&i.to_string())).unwrap();
    }
    let err = mgr.attach(&mut edit, "f", image("one more")).unwrap_err();
    assert_eq!(err, "Maximum of 16 attachments per message reached.");
    edit.set_selection(0, edit.text.len());
    edit.insert("x");
    mgr.attach(&mut edit, "f", image("one more")).unwrap();

    let mut edit = TextEdit::new("");
    let big = |c: u8| {
        AttachmentContent::Image(
            [PNG, &vec![c; MAX_SINGLE_ATTACHMENT_BYTES - PNG.len()]]
                .concat()
                .into(),
        )
    };
    mgr.attach(&mut edit, "1", big(1)).unwrap();
    mgr.attach(&mut edit, "2", big(2)).unwrap();
    let err = mgr.attach(&mut edit, "3", image("tiny")).unwrap_err();
    assert_eq!(err, "Attachments exceed the 20 MB total per-message limit.");
    mgr.attach(&mut edit, "1", big(1))
        .expect("already attached");
}

#[test]
fn files_are_judged_by_content() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let pick = |path: &Path| read(IngestSource::Picker, &[path], None);

    // A PNG named .txt is an image, and text named .png is text.
    let items = pick(&write("a.txt", PNG));
    assert!(matches!(
        &items[..],
        [IngestItem::Attach {
            content: AttachmentContent::Image(_),
            ..
        }]
    ));
    let items = pick(&write("b.png", b"hello"));
    assert!(matches!(
        &items[..],
        [IngestItem::Attach {
            content: AttachmentContent::File(_),
            ..
        }]
    ));

    for (name, bytes) in [
        ("doc.pdf", b"%PDF-1.7".as_slice()),
        ("tool", b"\x7fELF\0\0"),
    ] {
        let items = pick(&write(name, bytes));
        assert!(rejection(&items).starts_with(&format!("Unsupported file '{name}'")));
    }
    assert_eq!(
        rejection(&pick(&write("empty.md", b""))),
        "'empty.md' is empty and cannot be attached."
    );
    let huge = dir.path().join("huge.log");
    std::fs::File::create(&huge)
        .unwrap()
        .set_len(MAX_SINGLE_ATTACHMENT_BYTES as u64 + 1)
        .unwrap();
    assert_eq!(
        rejection(&pick(&huge)),
        "'huge.log' exceeds the 10 MB attachment size limit."
    );
    let gone = write("gone.rs", b"x");
    std::fs::remove_file(&gone).unwrap();
    assert_eq!(rejection(&pick(&gone)), "Failed to read 'gone.rs'.");
    assert!(rejection(&pick(dir.path())).contains("is a folder — use @folder"));

    let long = "é".repeat(MAX_TEXT_SNIPPET_BYTES);
    let items = pick(&write("long.txt", long.as_bytes()));
    let [
        IngestItem::Notice(notice),
        IngestItem::Attach { content, .. },
    ] = &items[..]
    else {
        panic!("{items:?}");
    };
    assert_eq!(
        notice,
        "Attached 'long.txt' (large text file truncated to 512 KB)."
    );
    let text = content.text().unwrap();
    assert!(text.ends_with("é\n… [truncated to 512 KB]"));
    assert!(text.len() < MAX_TEXT_SNIPPET_BYTES + 40);
}

#[test]
fn only_the_first_sixteen_files_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<PathBuf> = (0..18)
        .map(|i| {
            let path = dir.path().join(format!("{i}.txt"));
            std::fs::write(&path, "x").unwrap();
            path
        })
        .collect();
    let paths: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let items = read(IngestSource::Picker, &paths, None);
    assert_eq!(items.len(), 17);
    assert!(matches!(&items[0], IngestItem::Rejected(r) if r.starts_with("Only the first 16")));
}

#[test]
fn drops_inside_the_workspace_become_mentions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("src")).unwrap();
    for name in ["src/main.rs", "my notes.md"] {
        std::fs::write(root.join(name), "text").unwrap();
    }
    std::fs::write(root.join("a.png"), PNG).unwrap();
    let paths = [
        root.join("src"),
        root.join("src/main.rs"),
        root.join("my notes.md"),
        root.join("a.png"),
    ];
    let paths: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let items = read(IngestSource::Drop, &paths, Some(root));
    assert_eq!(items[0], IngestItem::Mentions("@src @src/main.rs".into()));
    let labels: Vec<_> = items[1..]
        .iter()
        .map(|i| match i {
            IngestItem::Attach { label, .. } => label.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(labels, ["my notes.md", "a.png"]);

    // Incognito sends no paths.
    let items = read(IngestSource::Drop, &paths[1..2], None);
    assert!(matches!(&items[..], [IngestItem::Attach { .. }]));
}

#[test]
fn pasted_paths_attach_images_or_stay_text() {
    let one = |text: &str| pasted_image_paths(text).map(|p| p[0].clone());
    assert_eq!(one("file:///tmp/a%20b.png"), Some("/tmp/a b.png".into()));
    assert_eq!(one("file://localhost/tmp/a.png"), Some("/tmp/a.png".into()));
    assert_eq!(one("'/tmp/my\\ shot.JPG'"), Some("/tmp/my shot.JPG".into()));
    assert_eq!(pasted_image_paths("/a.png\n/b.webp\n").unwrap().len(), 2);
    for text in [
        "https://x.dev/a.png",
        "a.png",
        "/etc/hosts",
        "/a.png\nhello",
        "",
    ] {
        assert_eq!(pasted_image_paths(text), None, "{text}");
    }

    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.png");
    std::fs::write(&real, PNG).unwrap();
    let fake = dir.path().join("fake.png");
    std::fs::write(&fake, "text").unwrap();
    let missing = dir.path().join("missing.png");
    let paste = |paths: &[&Path]| read(IngestSource::PastedText("raw".into()), paths, None);
    assert!(matches!(&paste(&[&real])[..], [IngestItem::Attach { .. }]));
    assert_eq!(paste(&[&real, &missing]), [IngestItem::Paste("raw".into())]);
    assert_eq!(
        rejection(&paste(&[&real, &fake])),
        "'fake.png' is not a valid PNG, JPEG, WebP, or GIF image."
    );
}

#[test]
fn a_mixed_clipboard_prefers_files_then_text_then_the_image() {
    let mut msg = MsgBarState::new();
    let mut edit = TextEdit::new("");
    let picture = ClipboardImage::from_rgba(1, 1, &[1, 2, 3, 255]).unwrap();

    let both = ClipboardContent::new("words").with_image(picture.clone());
    assert_eq!(
        msg.paste(&mut edit, &both, None),
        PasteOutcome::Done(Ok(()))
    );
    assert_eq!(edit.text, "words");

    let content = ClipboardContent::default().with_image(picture);
    assert_eq!(
        msg.paste(&mut edit, &content, None),
        PasteOutcome::Done(Ok(()))
    );
    assert_eq!(edit.text, "words [Image 1] ");

    let files = both.with_files([PathBuf::from("/tmp/x.rs")]);
    let outcome = msg.paste(&mut edit, &files, Some("/tmp".into()));
    let PasteOutcome::Read(request) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(request.source, IngestSource::Drop);
    assert_eq!(edit.text, "words [Image 1] ");

    // Text cut from here keeps its attachment.
    edit.set_selection(0, edit.text.len());
    let cut = ClipboardContent::new(edit.selected().to_string());
    press(&mut edit, Key::Backspace);
    assert_eq!(edit.text, "");
    msg.paste(&mut edit, &cut, None);
    assert_eq!(msg.attachments.build_payload(&edit).images.len(), 1);
    assert_eq!(edit.pills().count(), 1);
}

#[test]
fn enter_waits_for_files_and_editing_cancels_it() {
    let attach = |id| IngestBatch {
        id,
        items: vec![IngestItem::Attach {
            label: "a.png".into(),
            content: image("a"),
        }],
    };
    let mut msg = MsgBarState::new();
    let mut edit = TextEdit::new("");
    edit.insert("look");
    assert!(!msg.hold_until_loaded(&edit));

    let first = msg.begin_ingest(IngestSource::Picker, Vec::new(), None).id;
    let second = msg.begin_ingest(IngestSource::Picker, Vec::new(), None).id;
    assert!(msg.hold_until_loaded(&edit));
    assert!(msg.finish_ingest(&mut edit, attach(first)).is_empty());
    assert!(!msg.take_ready(&edit), "the second file is still loading");
    msg.finish_ingest(&mut edit, attach(second));
    assert!(msg.take_ready(&edit));
    assert!(!msg.take_ready(&edit));

    // Typing after Enter, or a file that cannot be read, keeps the message here.
    let id = msg.begin_ingest(IngestSource::Picker, Vec::new(), None).id;
    msg.hold_until_loaded(&edit);
    edit.insert("more");
    msg.finish_ingest(&mut edit, attach(id));
    assert!(!msg.take_ready(&edit));
    let id = msg.begin_ingest(IngestSource::Picker, Vec::new(), None).id;
    msg.hold_until_loaded(&edit);
    let items = vec![IngestItem::Rejected("no".into())];
    assert_eq!(
        msg.finish_ingest(&mut edit, IngestBatch { id, items }),
        ["no"]
    );
    assert!(!msg.take_ready(&edit));
}

#[test]
fn restored_attachments_get_free_numbers() {
    let mut msg = MsgBarState::new();
    let mut edit = TextEdit::new("");
    msg.attachments
        .attach(&mut edit, "a.png", image("a"))
        .unwrap();
    let sent = msg.take_submission(&mut edit, false).unwrap();
    msg.attachments
        .attach(&mut edit, "b.png", image("b"))
        .unwrap();
    msg.queue(crate::ComposerOp::Restore(Box::new(sent.draft)));
    msg.apply_pending(&mut edit);
    assert_eq!(edit.text, "[Image 2 · a.png] \n\n[Image 1 · b.png] ");
    assert_eq!(msg.attachments.build_payload(&edit).images.len(), 2);
}

#[test]
fn tokens_fences_and_previews_are_safe() {
    assert_eq!(compact_filename("a[1].png"), "a(1).png");
    assert_eq!(
        compact_filename("a-very-long-file-name-that-goes-on.rs"),
        "a-very-long-file…t-goes-on.rs"
    );
    assert_eq!(fence_for("plain"), "```");
    assert_eq!(fence_for("````md"), "`````");
    assert_eq!(preview("T", "a\nb"), "T\n\na\nb");
    assert!(preview("T", &"x\n".repeat(20)).ends_with("x\n…"));
    assert_eq!(preview("T", &"é".repeat(1000)).chars().count(), 324);

    assert_eq!(
        detect_image_mime(b"RIFF\0\0\0\0WEBPVP8 "),
        Some("image/webp")
    );
    assert_eq!(
        detect_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]),
        Some("image/jpeg")
    );
    assert_eq!(detect_image_mime(b"GIF89a"), Some("image/gif"));
    assert_eq!(detect_image_mime(b"%PDF"), None);

    // Typed text that looks like a token does not confuse the numbering.
    let mut edit = TextEdit::new("");
    edit.insert("[Image 7] and [Image x");
    let mut mgr = AttachmentManager::new();
    mgr.attach(&mut edit, "", image("a")).unwrap();
    assert!(edit.text.ends_with("[Image 8] "));
}
