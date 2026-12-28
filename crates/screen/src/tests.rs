// Ported from Herdr, crates/ghostty-vt/src/tests.rs (Apache-2.0, Herdr's LICENSE; source at commit
// b7a5ad1 of the herdr-core copy): the tests for program status, title, grapheme clustering and
// painting a fresh viewer. Changed: the asserts on query replies are gone (this reader never
// answers), and the paint test checks plain text and modes of a vt100 screen.
// The other tests, the fuzz loop and the recorded output are new.

use super::*;

const FIXTURE_LS: &[u8] = include_bytes!("../tests/fixtures/ls-color.bin");

fn terminal(cols: u16, rows: u16) -> Terminal {
    Terminal::new(cols, rows, 1 << 20)
}

fn has_control(text: &str) -> bool {
    text.chars().any(|c| c != '\n' && c.is_control())
}

#[test]
fn program_status_reports_and_title_changes_reach_us() {
    let mut t = terminal(80, 24);
    t.write(b"\x1b]7501;state=working:app=claude-code:progress=40\x1b\\");
    t.write(b"\x1b]7501;state=blocked:kind=permission:id=a/b:msg=QXBwbHk/\x07");
    t.write(b"\x1b]7501;state=clear\x1b\\\x1b]7501;state=bogus\x1b\\");
    let reports = t.take_status_reports();
    assert_eq!(reports.len(), 3, "{reports:?}");
    assert_eq!(
        (reports[0].state, reports[0].progress, reports[0].app.as_str()),
        ("working", Some(40), "claude-code")
    );
    assert_eq!(
        (reports[1].kind, reports[1].id.as_str(), reports[1].message.as_str()),
        (Some("permission"), "a/b", "Apply?")
    );
    assert_eq!(reports[2].state, "clear");
    assert!(t.take_status_reports().is_empty(), "a read empties the queue");

    assert!(!t.take_title_changed());
    t.write(b"\x1b]2;hi\x07");
    assert!(t.take_title_changed());
    assert_eq!(t.title(), "hi");
}

#[test]
fn grapheme_clustering_keeps_the_combined_character() {
    let mut t = terminal(10, 2);
    t.write("\u{270d}\u{fe0f}!".as_bytes());
    assert_eq!(t.plain_text().trim_end(), "\u{270d}\u{fe0f}!");
    t.write("e\u{301}x".as_bytes());
    assert!(t.plain_text().contains("e\u{301}x"), "{:?}", t.plain_text());
}

#[test]
fn a_painted_terminal_looks_the_same_on_a_fresh_one() {
    let mut t = terminal(30, 4);
    for i in 0..8 {
        t.write(format!("\x1b[31mline {i}\x1b[0m\r\n").as_bytes());
    }
    t.write(b"\x1b]2;my title\x07\x1b[?2026h\x1b[?1004hprompt> ");
    let mut fresh = terminal(30, 4);
    fresh.write(&t.paint(3));
    assert_eq!(fresh.screen_rows(), t.screen_rows());
    assert!(fresh.plain_text().contains("line 2"), "{:?}", fresh.plain_text());
    assert!(!fresh.plain_text().contains("line 1\n"), "history beyond 3 lines");
    assert_eq!(fresh.title(), "my title");
    assert!(fresh.dec_mode(1004));
    assert!(!fresh.dec_mode(2026), "synchronized output is not replayed");
}

#[test]
fn a_painted_alternate_screen_stays_alternate() {
    let mut alt = terminal(30, 4);
    alt.write(b"main\r\n\x1b[?1049h\x1b[2;3Hfull screen");
    let mut fresh = terminal(30, 4);
    fresh.write(&alt.paint(10));
    assert!(fresh.alt_screen());
    assert!(fresh.plain_text().contains("full screen"));
    assert!(!fresh.plain_text().contains("main"), "the primary screen is not part of the paint");
}

#[test]
fn plain_text_colours_and_cursor_moves() {
    let mut t = terminal(20, 3);
    t.write(b"hello\r\n\x1b[2;3H\x1b[1;31mred\x1b[0m");
    assert_eq!(
        t.screen_rows(),
        ["hello               ", "  red               ", "                    "]
    );
    let cursor = t.cursor();
    assert_eq!((cursor.row, cursor.col, cursor.visible), (1, 5, true));
    let lines = t.screen_lines();
    let red = &lines[1].cells[2];
    assert_eq!((red.text.as_str(), red.fg, red.bold), ("r", Color::Indexed(1), true));
    t.write(b"\x1b[38;2;1;2;3m\x1b[7m!\x1b[?25l");
    let lines = t.screen_lines();
    let last = &lines[1].cells[5];
    assert_eq!((last.fg, last.bg, last.inverse), (Color::Rgb(1, 2, 3), Color::Default, true));
    assert!(!t.cursor().visible);
}

#[test]
fn the_alternate_screen_keeps_the_primary_screen_when_left() {
    let mut t = terminal(20, 3);
    t.write(b"primary");
    t.write(b"\x1b[?1049h\x1b[HALT");
    assert!(t.alt_screen());
    assert!(t.plain_text().contains("ALT") && !t.plain_text().contains("primary"));
    t.write(b"\x1b[?1049l");
    assert!(!t.alt_screen());
    assert!(t.plain_text().contains("primary"));
}

#[test]
fn wide_and_combining_characters_take_their_columns() {
    let mut t = terminal(6, 2);
    t.write("上A\u{301}".as_bytes());
    let lines = t.screen_lines();
    let cells = &lines[0].cells;
    assert!(cells[0].wide && cells[0].text == "上");
    assert!(!cells[1].wide && cells[1].text.is_empty(), "second column of a wide character");
    assert_eq!(cells[2].text, "A\u{301}");
    assert_eq!(t.screen_rows()[0], "上A\u{301}   ", "wide characters use two columns");
}

#[test]
fn resize_changes_the_size_and_keeps_the_visible_rows_that_fit() {
    let mut t = terminal(10, 3);
    t.write(b"abcdef\r\nxyz");
    t.resize(4, 2);
    assert_eq!(t.size(), (4, 2));
    assert_eq!(t.screen_rows(), ["abcd", "xyz "]);
    t.resize(0, 0);
    assert_eq!(t.size(), (1, 1), "sizes below one become one");
    t.resize(u16::MAX, 1);
    assert_eq!(t.size().0, MAX_SIZE, "sizes above the limit are cut");
}

#[test]
fn split_sequences_read_the_same_as_whole_ones() {
    let whole: &[u8] = b"\x1b[1;31mA\x1b]2;ti\xc3\xa9tle\x07\xe4\xb8\x8aB\x1b[?1049h";
    let mut expected = terminal(20, 3);
    expected.write(whole);
    for split in 0..=whole.len() {
        let mut t = terminal(20, 3);
        t.write(&whole[..split]);
        t.write(&whole[split..]);
        assert_eq!(t.screen_rows(), expected.screen_rows(), "split at {split}");
        assert_eq!(t.title(), "tiétle", "split at {split}");
        assert!(t.alt_screen());
    }
}

#[test]
fn dec_modes_report_what_the_program_set() {
    let mut t = terminal(20, 3);
    t.write(b"\x1b[?1004h\x1b[?2048h\x1b[?1000h\x1b[?1006h\x1b[?2004h");
    assert!(
        t.dec_mode(1004)
            && t.dec_mode(2048)
            && t.dec_mode(1000)
            && t.dec_mode(1006)
            && t.dec_mode(2004)
    );
    assert!(!t.dec_mode(1003));
    t.write(b"\x1b[?1004l\x1b[?2048l");
    assert!(!t.dec_mode(1004) && !t.dec_mode(2048));
}

#[test]
fn unhandled_osc_goes_to_the_handler_and_clipboard_is_never_touched() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let sink = Arc::clone(&seen);
    let mut t = terminal(20, 3);
    t.set_osc_handler(Box::new(move |params| {
        sink.lock().unwrap().push(params.join(&b';'));
    }));
    t.write(b"\x1b]1337;Custom=1\x07\x1b]7501;state=idle\x07");
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [b"1337;Custom=1".to_vec(), b"7501;state=idle".to_vec()]
    );
    assert_eq!(t.take_status_reports().len(), 1);
    // vt100 takes OSC 52 itself and does nothing with it: no handler call, no clipboard.
    t.write(b"\x1b]52;c;SGVsbG8=\x07\x1b]52;c;?\x07");
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert!(!has_control(&t.plain_text()));
}

#[test]
fn queues_and_titles_are_capped() {
    let mut t = terminal(20, 3);
    for _ in 0..(MAX_PENDING_STATUS + 50) {
        t.write(b"\x1b]7501;state=working\x07");
    }
    assert_eq!(t.take_status_reports().len(), MAX_PENDING_STATUS);
    t.write(format!("\x1b]2;{}\x07", "t".repeat(4000)).as_bytes());
    assert!(t.title().len() <= MAX_TITLE_BYTES);
    t.write(b"\x1b]2;\x1b[31mbad\x07\x01");
    assert!(!has_control(&t.title()), "{:?}", t.title());
}

#[test]
fn an_overlong_osc_is_cut_and_does_not_break_the_screen() {
    let mut t = terminal(20, 3);
    let mut seq = b"\x1b]7501;state=working:app=".to_vec();
    seq.extend(std::iter::repeat_n(b'x', 5000));
    seq.extend_from_slice(b"\x07ok");
    t.write(&seq);
    assert!(t.take_status_reports().len() <= 1);
    assert!(t.plain_text().trim_end().ends_with("ok"), "{:?}", t.plain_text());
}

#[test]
fn scrollback_is_bounded_by_its_byte_budget() {
    let mut t = Terminal::new(80, 4, 10 * 80 * CELL_BYTES);
    for i in 0..1000 {
        t.write(format!("line {i}\r\n").as_bytes());
    }
    let history = t.history_lines();
    assert!(history.len() <= 10, "{}", history.len());
    assert!(t.plain_text().contains("line 999"));
    assert!(t.plain_text().contains("line 99"));
}

#[test]
fn recorded_ls_colour_output_reads_as_names_with_style() {
    let mut t = terminal(40, 10);
    t.write(FIXTURE_LS);
    assert_eq!(t.plain_text(), "alpha.txt\nbeta.txt\ndocs");
    let lines = t.screen_lines();
    let docs = &lines[2].cells[0];
    assert_eq!((docs.text.as_str(), docs.fg, docs.bold), ("d", Color::Indexed(4), true));
    assert_eq!(lines[0].cells[0].fg, Color::Default);
}

/// Small xorshift generator, so the loop below is the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> usize {
        (self.next() % n) as usize
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        const SPECIAL: &[u8] =
            b"\x1b[]?;:0123456789mHJKhlrPSTc\\\x07\r\n\t\x08\x9b\x9d\x90\x18\x1a";
        (0..len)
            .map(|_| match self.below(4) {
                0 => SPECIAL[self.below(SPECIAL.len() as u64)],
                1 => b'a' + self.below(26) as u8,
                2 => self.next() as u8,
                _ => b' ',
            })
            .collect()
    }
}

#[test]
fn random_bytes_in_random_splits_never_panic_or_break_the_text() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..400 {
        let cols = 1 + rng.below(120) as u16;
        let rows = 1 + rng.below(40) as u16;
        let mut t = Terminal::new(cols, rows, rng.below(1 << 16));
        let len = rng.below(3000);
        let data = rng.bytes(len);
        let mut at = 0;
        while at < data.len() {
            let end = (at + 1 + rng.below(64)).min(data.len());
            t.write(&data[at..end]);
            if rng.below(20) == 0 {
                t.resize(1 + rng.below(120) as u16, 1 + rng.below(40) as u16);
            }
            at = end;
        }
        let text = t.plain_text();
        assert!(!has_control(&text), "{text:?}");
        assert!(t.screen_rows().iter().all(|row| !has_control(row)));
        assert!(!has_control(&t.title()));
        let _ = t.paint(rng.below(8));
        let _ = t.take_status_reports();
        let _ = t.take_title_changed();
    }
}

fn rss_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Run once by hand: `cargo test -p yukioshi-agent-screen -- --ignored --nocapture`.
#[test]
#[ignore]
fn measure_ten_megabytes_of_output_and_one_screen() {
    let line = b"\x1b[31m\x1b[1mline with some text and a \xe4\xb8\x8a wide character\x1b[0m\r\n";
    let chunk: Vec<u8> = (0..4096).map(|i| line[i % line.len()]).collect();
    let total: usize = 10 << 20;
    let rss_before = rss_kib();
    let mut t = Terminal::new(200, 50, 1 << 20);
    let started = std::time::Instant::now();
    let mut written = 0;
    while written < total {
        t.write(&chunk);
        written += chunk.len();
    }
    let elapsed = started.elapsed();
    let rss_after = rss_kib();
    println!("10 MiB written in {elapsed:?} ({:.1} MiB/s)", 10.0 / elapsed.as_secs_f64());
    println!(
        "RSS before {rss_before:?} KiB, after {rss_after:?} KiB (one 200x50 screen, 1 MiB scrollback)"
    );
    println!("history rows kept: {}", t.history_lines().len());
}

#[test]
fn conpty_style_cursor_moves_keep_each_line_on_its_own_row() {
    // ConPTY may paint a screen with absolute moves instead of line feeds, around cursor
    // visibility and title sequences. Each line must still read as its own row, with the spaces
    // that a relative move leaves in front of it.
    let cases: [(&[u8], &str); 3] = [
        (b"\x1b[2J\x1b[Hline 1\x1b[2;1Hline 2\x1b[3;1Hline 3", "line 1\nline 2\nline 3"),
        (
            b"\x1b[?25l\x1b]0;title\x07\x1b[2J\x1b[H\x1b[?25hline 1\x1b[2;1H\x1b[?25l\x1b]2;t\x1b\\line 2\x1b[3;1Hline 3\x1b[?25h",
            "line 1\nline 2\nline 3",
        ),
        (
            b"\x1b[2J\x1b[Hline 1\x1b[2;1H\x1b[2Cline 2\x1b[3;1H\x1b[3Xline 3",
            "line 1\n  line 2\nline 3",
        ),
    ];
    for (stream, expected) in cases {
        let mut t = terminal(80, 24);
        t.write(stream);
        assert_eq!(t.plain_text(), expected, "stream {:?}", String::from_utf8_lossy(stream));
    }
}
