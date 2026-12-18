use gpui::Keystroke;
use minicode_terminal::TermMode;
use minicode_terminal::keys::{IS_MAC, Wheel, bytes_for, paste_bytes, wheel};

fn key(text: &str) -> Keystroke {
    Keystroke::parse(text).expect("a keystroke")
}

mod keys {
    use super::*;

    #[test]
    fn option_left_is_shell_word_movement_even_in_application_cursor_mode() {
        if !IS_MAC {
            return;
        }
        assert_eq!(
            bytes_for(&key("alt-left"), TermMode::APP_CURSOR),
            Some(b"\x1bb".to_vec())
        );
        assert_eq!(
            bytes_for(&key("cmd-left"), TermMode::APP_CURSOR),
            Some(b"\x01".to_vec())
        );
        assert_eq!(
            bytes_for(&key("cmd-backspace"), TermMode::empty()),
            Some(b"\x15".to_vec())
        );
    }

    #[test]
    fn arrows_follow_the_cursor_key_mode() {
        assert_eq!(
            bytes_for(&key("up"), TermMode::empty()),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            bytes_for(&key("up"), TermMode::APP_CURSOR),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            bytes_for(&key("shift-up"), TermMode::APP_CURSOR),
            Some(b"\x1b[1;2A".to_vec())
        );
        assert_eq!(bytes_for(&key("ctrl-c"), TermMode::empty()), Some(vec![3]));
    }

    #[test]
    fn a_bracketed_mode_paste_is_wrapped_and_cannot_end_early() {
        assert_eq!(
            paste_bytes("a\nb\x1b[201~", TermMode::BRACKETED_PASTE),
            b"\x1b[200~a\rb\x1b[201~".to_vec()
        );
        assert_eq!(paste_bytes("a\r\nb", TermMode::empty()), b"a\rb".to_vec());
    }

    #[test]
    fn the_wheel_scrolls_back_in_the_shell_and_does_nothing_under_a_tui_without_mouse_mode() {
        assert_eq!(wheel(3, 0, 0, TermMode::empty()), Wheel::Scrollback(3));
        assert_eq!(
            wheel(3, 0, 0, TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL),
            Wheel::Ignored
        );
        assert_eq!(
            wheel(
                -1,
                4,
                9,
                TermMode::ALT_SCREEN | TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE
            ),
            Wheel::Report(b"\x1b[<65;10;5M".to_vec())
        );
    }

    #[test]
    fn a_click_and_drag_report_the_button_cell_and_modifiers_as_xterm_does() {
        use gpui::{Modifiers, MouseButton};
        use minicode_terminal::keys::{Pointer, mouse_report};
        let none = Modifiers::none();
        let sgr = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        assert_eq!(
            mouse_report(Pointer::Press(MouseButton::Left), 4, 9, &none, sgr),
            Some(b"\x1b[<0;10;5M".to_vec())
        );
        assert_eq!(
            mouse_report(Pointer::Drag(MouseButton::Left), 4, 10, &none, sgr),
            Some(b"\x1b[<32;11;5M".to_vec())
        );
        assert_eq!(
            mouse_report(
                Pointer::Release(MouseButton::Right),
                0,
                0,
                &Modifiers::control(),
                sgr
            ),
            Some(b"\x1b[<18;1;1m".to_vec())
        );
        assert_eq!(
            mouse_report(Pointer::Move, 0, 0, &none, sgr),
            None,
            "plain motion needs any-event tracking (1003)"
        );
        let legacy = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(
            mouse_report(Pointer::Release(MouseButton::Left), 1, 2, &none, legacy),
            Some(vec![0x1b, b'[', b'M', 35, 35, 34])
        );
        assert_eq!(
            mouse_report(Pointer::Drag(MouseButton::Left), 1, 2, &none, legacy),
            None,
            "click-only tracking (1000) sends no drags"
        );
        assert_eq!(
            mouse_report(
                Pointer::Press(MouseButton::Left),
                0,
                0,
                &none,
                TermMode::empty()
            ),
            None
        );
    }
}
