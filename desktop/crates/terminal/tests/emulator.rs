use minicode_terminal::{
    CellColor, CursorShape, Emulator, QueryColors, SCROLLBACK_LINES, TermEvent,
};
use minicode_theme::{Rgb, terminal_indexed};

const QUERY: QueryColors = QueryColors {
    foreground: [0xeb, 0xeb, 0xeb],
    background: [0x17, 0x17, 0x17],
    cursor: [0x4d, 0xa3, 0xf5],
};

mod emulator {
    use super::*;

    #[test]
    fn a_256_colour_sgr_sets_the_cell_to_xterms_palette_entry() {
        let mut terminal = Emulator::new(20, 2);
        terminal.feed(b"\x1b[38;5;196mX\x1b[48;5;244mY");
        let line = &terminal.snapshot().lines[0];
        assert_eq!(line[0].fg, CellColor::Indexed(196));
        assert_eq!(terminal_indexed(196), Rgb { r: 255, g: 0, b: 0 });
        assert_eq!(line[1].bg, CellColor::Indexed(244));
        assert_eq!(
            terminal_indexed(244),
            Rgb {
                r: 128,
                g: 128,
                b: 128
            }
        );
        assert_eq!(
            terminal_indexed(16 + 36 + 6 + 1),
            Rgb {
                r: 95,
                g: 95,
                b: 95
            }
        );
    }

    #[test]
    fn an_osc_7_split_across_two_feeds_reports_its_cwd() {
        let mut terminal = Emulator::new(20, 2);
        assert_eq!(terminal.feed(b"$ \x1b]7;file://h/tm"), Vec::new());
        assert_eq!(
            terminal.feed(b"p%20dir\x07"),
            vec![TermEvent::Cwd("/tmp dir".into())]
        );
        assert_eq!(terminal.row_text(0), "$");
    }

    #[test]
    fn an_osc_11_query_replies_with_the_injected_background() {
        let mut terminal = Emulator::new(20, 2);
        terminal.set_query_colors(QUERY);
        assert_eq!(
            terminal.feed(b"\x1b]11;?\x07"),
            vec![TermEvent::Reply(
                b"\x1b]11;rgb:1717/1717/1717\x1b\\".to_vec()
            )]
        );
        assert_eq!(
            terminal.feed(b"\x1b]10;?\x1b\\"),
            vec![TermEvent::Reply(
                b"\x1b]10;rgb:ebeb/ebeb/ebeb\x1b\\".to_vec()
            )]
        );
    }

    #[test]
    fn a_status_query_answers_as_typed_input() {
        let mut terminal = Emulator::new(20, 2);
        let events = terminal.feed(b"\x1b[6n");
        assert_eq!(events, vec![TermEvent::Write(b"\x1b[1;1R".to_vec())]);
    }

    #[test]
    fn scrollback_keeps_xterms_five_thousand_lines() {
        let mut terminal = Emulator::new(20, 10);
        let output: String = (0..6_000).map(|line| format!("{line}\r\n")).collect();
        terminal.feed(output.as_bytes());
        assert_eq!(terminal.history_lines(), SCROLLBACK_LINES);
        assert_eq!(SCROLLBACK_LINES, 5_000);
    }

    #[test]
    fn the_cursor_starts_as_a_blinking_bar() {
        let terminal = Emulator::new(20, 2);
        let cursor = terminal.snapshot().cursor.expect("a visible cursor");
        assert_eq!((cursor.shape, cursor.blinking), (CursorShape::Beam, true));
    }

    #[test]
    fn clear_keeps_the_prompt_line_and_drops_the_scrollback() {
        let mut terminal = Emulator::new(20, 3);
        terminal.feed(b"one\r\ntwo\r\nthree\r\nfour\r\n$ ls");
        terminal.clear();
        assert_eq!(terminal.history_lines(), 0);
        assert_eq!(terminal.row_text(0), "$ ls");
        assert_eq!(terminal.row_text(1), "");
    }
}
