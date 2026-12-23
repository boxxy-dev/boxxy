use super::*;

fn image(n: usize) -> Attachment {
    let bytes = format!("\u{89}PNG {n}").into_bytes();
    Attachment::new(
        format!("[Image {n}]"),
        String::new(),
        AttachmentContent::Image(bytes.into()),
    )
}

fn entry(n: usize) -> HistoryEntry {
    HistoryEntry {
        text: format!("msg {n}"),
        attachments: vec![image(n)],
    }
}

#[test]
fn keeps_a_hundred_entries_and_the_newest_images() {
    let mut shared = Shared::default();
    for n in 50..160 {
        assert!(shared.push(entry(n)));
    }
    assert!(!shared.push(entry(159)), "a repeat");
    assert_eq!(shared.entries.len(), 100);
    assert!(shared.entries[79].attachments.is_empty());
    assert_eq!(shared.entries[80].attachments.len(), 1);

    // Saved entries go first, even when they arrive late.
    let mut shared = Shared::default();
    shared.push(entry(2));
    shared.prepend(vec![entry(1), entry(2)]);
    let texts: Vec<_> = shared.entries.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["msg 1", "msg 2"]);
}

#[test]
fn attachments_survive_saving() {
    let all = [
        image(1),
        Attachment::new("[File 1 · a.rs]".into(), "a.rs".into(), {
            AttachmentContent::File("fn main() {}".into())
        }),
        Attachment::new(
            "[Pasted ~2 lines]".into(),
            String::new(),
            AttachmentContent::Snippet("a\nb".into()),
        ),
    ];
    let read = decode(&encode(&all));
    assert_eq!(read.len(), 3);
    for (a, b) in all.iter().zip(&read) {
        assert_eq!(
            (&a.token, &a.label, &a.content),
            (&b.token, &b.label, &b.content)
        );
    }
    assert!(decode("not json").is_empty());
}
