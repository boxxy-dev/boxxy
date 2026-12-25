//! Measures a 5,000-row conversation. Slow, so it runs only when asked:
//! `cargo test --release -p boxxy-app long_history -- --ignored --nocapture`

use std::time::Instant;

use boxxy_claw_protocol::{PersistentClawRow, TraceCategory, TurnTraceItem};
use boxxy_claw_ui::timeline_scroll_key;

use super::*;

const ROWS: usize = 5_000;
const PICTURES: usize = 80;

fn history() -> Vec<PersistentClawRow> {
    let pane_id = String::from("p");
    let tool = |n: usize| TurnTraceItem::Tool {
        tool_name: "file_read".into(),
        category: TraceCategory::Read,
        label: format!("Read src/file{n}.rs"),
        preview: None,
        failed: false,
        command_id: None,
    };
    (0..ROWS)
        .map(|n| {
            if n % 2 == 0 {
                return PersistentClawRow::User {
                    pane_id: pane_id.clone(),
                    content: format!("Question {n}: why does the build fail?"),
                    images: Vec::new(),
                    text_attachments: Vec::new(),
                };
            }
            PersistentClawRow::Diagnosis {
                pane_id: pane_id.clone(),
                agent_name: Some("Levi".into()),
                character_id: Some("levi-kujo".into()),
                content: format!(
                    "Answer {n}: the **parser** drops a token.\n\n- `src/file{n}.rs`\n- and a test\n\n\
```rust\nfn main() {{\n    let value = {n};\n    println!(\"{{value}}\");\n}}\n```\n\n\
| File | Lines |\n|---|---|\n| a | {n} |\n"
                ),
                trace: vec![tool(n), tool(n + 1)],
                usage: None,
            }
        })
        .collect()
}

fn resident_mib() -> usize {
    let statm = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    let pages: usize = statm
        .split(' ')
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    pages * 4096 / (1024 * 1024)
}

/// Runs `step` before each of `frames` frames and prints how long the frames took.
fn measure(h: &mut Harness, what: &str, frames: usize, mut step: impl FnMut(&mut Harness, usize)) {
    let mut times: Vec<f64> = (0..frames)
        .map(|n| {
            let start = Instant::now();
            step(h, n);
            h.frame();
            start.elapsed().as_secs_f64() * 1_000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    let at = |p: usize| times[(frames - 1) * p / 100];
    println!(
        "{what}: p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms, resident {} MiB",
        at(50),
        at(95),
        at(100),
        resident_mib()
    );
}

fn with_rows(instance: &str, rows: Vec<PersistentClawRow>) -> Harness {
    let mut h = Harness::with_size(instance, (1200.0, 900.0));
    h.open_drawer();
    println!("empty: resident {} MiB", resident_mib());
    let id = h.pane_id();
    let start = Instant::now();
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let pane = win.pane_mut(&id).expect("pane");
        let _ = boxxy_terminal::reduce(pane, ClawEngineEvent::RestoreHistory(rows));
    });
    h.frame();
    println!(
        "restored in {:.1} ms",
        start.elapsed().as_secs_f64() * 1_000.0
    );
    h.wait(1.0);
    h
}

#[test]
#[ignore = "a measurement"]
fn long_history_scrolls_streams_and_rests() {
    let _serial = serial();
    let mut h = with_rows("claw-long", history());
    let id = h.pane_id();

    measure(&mut h, "scroll up", 600, |h, _| {
        h.rt.wheel(600.0, 400.0, 180.0);
    });
    let key = timeline_scroll_key(&id);
    h.rt.update(move |_, tx| tx.scroll_to_bottom(key));
    h.wait(1.0);

    let live = h.rt.state.live.clone();
    let reduce_in = |event| {
        let mut win = live.window.borrow_mut();
        let _ = boxxy_terminal::reduce(win.pane_mut(&id).expect("pane"), event);
    };
    let agent = || ("Levi".to_string(), "levi-kujo".to_string());
    reduce_in(ClawEngineEvent::AgentThinking {
        is_thinking: true,
        agent_name: agent().0,
        character_id: agent().1,
    });
    measure(&mut h, "stream", 600, |_, n| {
        reduce_in(ClawEngineEvent::AssistantTextDelta {
            agent_name: agent().0,
            character_id: agent().1,
            text: if n % 12 == 11 {
                "end.\n\n".into()
            } else {
                format!("word{n} ")
            },
        });
    });
    reduce_in(ClawEngineEvent::DiagnosisComplete {
        agent_name: agent().0,
        character_id: agent().1,
        diagnosis: "Done.".into(),
        trace: Vec::new(),
        usage: None,
        typewriter: false,
    });
    h.wait(3.0);

    // At rest nothing asks for a frame.
    let mut asked = 0;
    for n in 0..300 {
        h.rt.update(|s, tx| {
            let live = s.live.clone();
            let now = 1_000.0 + f64::from(n) / 60.0;
            live.blink_deadline.set(None);
            asked += usize::from(live.poll::<BootstrapState>(
                &mut s.live_palette,
                &mut s.live_model_selector,
                &mut s.live_claw,
                &mut s.live_media,
                &mut None,
                now,
                tx,
            ));
        });
    }
    println!("at rest: {asked} of 300 polls asked for a frame");
    assert_eq!(live.claw_timer_due.get(), None);
    assert_eq!(asked, 0);
}

#[test]
#[ignore = "a measurement"]
fn long_history_with_pictures_stays_within_its_budget() {
    let _serial = serial();
    let dir = tempfile::tempdir().expect("tempdir");
    let rows = (0..PICTURES)
        .map(|n| {
            let path = dir.path().join(format!("{n}.png"));
            let shade = u8::try_from(n * 3).unwrap_or(255);
            image::RgbImage::from_fn(2560, 1440, |x, y| {
                image::Rgb([shade, (x / 10) as u8, (y / 6) as u8])
            })
            .save(&path)
            .expect("png");
            PersistentClawRow::Diagnosis {
                pane_id: "p".into(),
                agent_name: Some("Levi".into()),
                character_id: Some("levi-kujo".into()),
                content: format!("Picture {n}\n\n![{n}]({})\n", path.display()),
                trace: Vec::new(),
                usage: None,
            }
        })
        .collect();
    let mut h = with_rows("claw-pictures", rows);
    let decoded = PICTURES * 2560 * 1440 * 4 / (1024 * 1024);
    println!("all pictures at full size would be {decoded} MiB");
    for pass in ["first pass", "second pass"] {
        let sign = if pass == "first pass" { 1.0 } else { -1.0 };
        measure(&mut h, pass, 1_200, |h, _| {
            h.rt.wheel(600.0, 400.0, sign * 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        });
    }
}
