//! Resizing at a live shell prompt: the prompt keeps its rows, everything else reflows.

use crate::engine::grid::Dimensions;
use crate::terminal::headless::HeadlessTerminal;

const PROMPT: &str = "~/Projects/boxxy-dev/boxxy-rune main 1.100.0";

/// Redraws a two-line prompt like fish and zsh do on `SIGWINCH`: move up by the rows it drew
/// last time, clear to the end of the screen, and draw for the new width.
struct FakeShell {
    mark: &'static str,
    command: &'static str,
}

impl FakeShell {
    fn new(mark: &'static str) -> Self {
        Self { mark, command: "" }
    }

    fn draw(&self, h: &mut HeadlessTerminal, columns: usize) {
        let skip = PROMPT.len().saturating_sub(columns);
        h.feed(
            format!(
                "\x1b]133;{}\x07{}\r\n> \x1b]133;B\x07{}",
                self.mark,
                &PROMPT[skip..],
                self.command
            )
            .as_bytes(),
        );
    }

    fn resize(&self, h: &mut HeadlessTerminal, columns: usize, lines: usize) {
        h.resize(columns, lines);
        h.feed(b"\r\x1b[1A\x1b[J");
        self.draw(h, columns);
    }
}

fn screen(h: &HeadlessTerminal, lines: usize) -> Vec<String> {
    (0..lines).map(|row| h.row_text_trimmed(row)).collect()
}

fn cursor(h: &HeadlessTerminal) -> (i32, usize) {
    let point = h.term.grid().cursor.point;
    (point.line.0, point.column.0)
}

fn history(h: &HeadlessTerminal) -> usize {
    h.term.grid().history_size()
}

#[test]
fn prompt_stays_on_its_row_through_resize_cycles() {
    let shell = FakeShell::new("A;click_events=1");
    let mut h = HeadlessTerminal::new(80, 10);
    shell.draw(&mut h, 80);
    let before = screen(&h, 10);

    for _ in 0..5 {
        for columns in [60, 40, 20, 12, 30, 80] {
            shell.resize(&mut h, columns, 10);
            assert_eq!(cursor(&h), (1, 2), "at {columns} columns");
        }
    }

    assert_eq!(screen(&h, 10), before);
    assert_eq!(history(&h), 0);
}

#[test]
fn prompt_at_the_bottom_leaves_no_copies_in_scrollback() {
    let shell = FakeShell::new("A");
    let mut h = HeadlessTerminal::new(80, 6);
    for i in 0..10 {
        h.feed(format!("line {i}\r\n").as_bytes());
    }
    shell.draw(&mut h, 80);
    let (before, rows) = (screen(&h, 6), history(&h));

    for columns in [30, 80, 20, 80, 10, 80] {
        shell.resize(&mut h, columns, 6);
    }

    assert_eq!(screen(&h, 6), before);
    assert_eq!(history(&h), rows);
}

#[test]
fn output_above_the_prompt_still_reflows() {
    let shell = FakeShell::new("A");
    let mut h = HeadlessTerminal::new(20, 8);
    h.feed(b"abcdefghijklmnop\r\n");
    shell.draw(&mut h, 20);

    shell.resize(&mut h, 10, 8);
    assert_eq!(screen(&h, 4), ["abcdefghij", "klmnop", "in 1.100.0", ">"]);
    assert_eq!(cursor(&h), (3, 2));

    shell.resize(&mut h, 20, 8);
    assert_eq!(h.row_text_trimmed(0), "abcdefghijklmnop");
    assert_eq!(h.row_text_trimmed(2), ">");
    assert_eq!(cursor(&h), (2, 2));
}

#[test]
fn reflowed_output_pushes_a_bottom_prompt_without_cutting_it() {
    let shell = FakeShell::new("A");
    let mut h = HeadlessTerminal::new(20, 4);
    h.feed(b"abcdefghijklmnop\r\nqrstuvwxyz012345\r\n");
    shell.draw(&mut h, 20);

    h.resize(10, 4);
    assert_eq!(cursor(&h), (3, 2));
    assert_eq!(h.row_text_trimmed(3), ">");
    assert_eq!(h.row_text_trimmed(1), "012345");
    assert_eq!(history(&h), 2);
}

#[test]
fn partial_output_line_above_the_prompt_is_not_joined_to_it() {
    let mut h = HeadlessTerminal::new(10, 5);
    // zsh pads a line without a trailing newline until the cursor wraps.
    h.feed(b"foo%         \r\x1b]133;A\x07left right\r\n> \x1b]133;B\x07");
    h.resize(16, 5);
    assert_eq!(screen(&h, 3), ["foo%", "left right", ">"]);
    assert_eq!(cursor(&h), (2, 2));
}

#[test]
fn height_and_width_change_together() {
    let shell = FakeShell::new("A");
    let mut h = HeadlessTerminal::new(80, 10);
    shell.draw(&mut h, 80);
    for (columns, lines) in [(20, 4), (60, 12), (10, 2), (80, 10)] {
        shell.resize(&mut h, columns, lines);
        assert_eq!(cursor(&h), (1, 2), "at {columns}x{lines}");
    }
    assert_eq!(h.row_text_trimmed(0), PROMPT);
}

#[test]
fn only_a_redrawing_shell_at_its_prompt_is_kept() {
    let wraps = |feed: &[u8]| {
        let mut h = HeadlessTerminal::new(20, 6);
        h.feed(feed);
        h.resize(10, 6);
        h.row_text_trimmed(1) == "klmnop"
    };

    // No marks, `redraw=0`, a running command and a reset terminal reflow as usual.
    assert!(wraps(b"abcdefghijklmnop"));
    assert!(wraps(b"\x1b]133;A;cl=line;redraw=0\x07abcdefghijklmnop"));
    assert!(wraps(b"\x1b]133;A\x07\x1b]133;C\x07abcdefghijklmnop"));
    assert!(wraps(b"\x1b]133;A\x07$ \x1bcabcdefghijklmnop"));

    assert!(!wraps(b"\x1b]133;A\x07abcdefghijklmnop"));
    assert!(!wraps(b"\x1b]133;A;redraw=1;cl=line\x07abcdefghijklmnop"));
}

#[test]
fn redraw_option_does_not_hide_click_to_move() {
    let mut h = HeadlessTerminal::new(20, 6);
    h.feed(b"\x1b]133;A;redraw=0;cl=line\x07$ ");
    assert_eq!(h.term.cl_mode.as_deref(), Some("line"));
}

#[test]
fn secondary_prompt_keeps_only_its_own_rows() {
    let mut h = HeadlessTerminal::new(20, 6);
    h.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07for x in abcdefgh\r\n");
    h.feed(b"\x1b]133;P;k=s\x07for> ");
    h.resize(10, 6);
    // zsh redraws only the `for>` line, so the first line has to survive in full.
    assert_eq!(screen(&h, 3), ["$ for x in", " abcdefgh", "for>"]);
    assert_eq!(cursor(&h), (2, 5));
}

#[test]
fn prompt_is_kept_while_a_full_screen_app_is_open() {
    let shell = FakeShell::new("A");
    let mut h = HeadlessTerminal::new(80, 10);
    shell.draw(&mut h, 80);
    // A key binding such as fzf's opens the alternate screen without `OSC 133;C`.
    h.feed(b"\x1b[?1049h");
    h.resize(20, 10);
    h.resize(80, 10);
    h.feed(b"\x1b[?1049l");
    assert_eq!(cursor(&h), (1, 2));
}

#[test]
fn wide_character_cut_by_the_edge_leaves_no_half() {
    let mut h = HeadlessTerminal::new(10, 4);
    h.feed("\x1b]133;A\x07abcd\u{1f980}x".as_bytes());
    h.resize(5, 4);
    assert_eq!(h.row_text_trimmed(0), "abcd");
    h.resize(10, 4);
    assert_eq!(h.row_text_trimmed(0), "abcd");
}
