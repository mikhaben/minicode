use gpui::{ClipboardItem, Focusable, TestAppContext};
use minicode_terminal::element::TerminalLook;
use minicode_terminal::{TerminalView, TerminalViewEvent};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::field;

mod edit_menu {
    use super::*;

    #[gpui::test]
    fn the_edit_menus_select_all_copy_and_paste_reach_a_focused_terminal(cx: &mut TestAppContext) {
        let look = cx.update(|cx| TerminalLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), cx));
        let (view, cx) = cx.add_window_view(|_, cx| TerminalView::new(look, cx));
        let input = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let typed = input.clone();
        let _events = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &TerminalViewEvent, _| {
                if let TerminalViewEvent::Input(bytes) = event {
                    typed.borrow_mut().extend(bytes);
                }
            })
        });
        view.update(cx, |view, cx| view.feed(b"$ echo ok\r\nok", cx));
        cx.update(|window, cx| {
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.run_until_parked();

        cx.dispatch_action(field::SelectAll);
        assert!(view.read_with(cx, |view, _| view.emulator().has_selection()));
        cx.dispatch_action(field::Copy);
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert!(
            copied
                .as_deref()
                .is_some_and(|text| text.contains("echo ok")),
            "{copied:?}"
        );

        cx.write_to_clipboard(ClipboardItem::new_string("ls".into()));
        cx.dispatch_action(field::Paste);
        cx.run_until_parked();
        assert_eq!(input.borrow().as_slice(), b"ls");
    }

    #[gpui::test]
    fn a_click_and_drag_in_a_mouse_mode_program_reach_it_instead_of_selecting(
        cx: &mut TestAppContext,
    ) {
        use gpui::{Modifiers, MouseButton, point, px};
        let look = cx.update(|cx| TerminalLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), cx));
        let (view, cx) = cx.add_window_view(|_, cx| TerminalView::new(look, cx));
        cx.simulate_resize(gpui::size(px(640.), px(400.)));
        let input = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let typed = input.clone();
        let _events = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &TerminalViewEvent, _| {
                if let TerminalViewEvent::Input(bytes) = event {
                    typed.borrow_mut().extend(bytes);
                }
            })
        });
        view.update(cx, |view, cx| view.feed(b"\x1b[?1002h\x1b[?1006hmenu", cx));
        cx.run_until_parked();
        let (from, to) = (point(px(40.), px(30.)), point(px(140.), px(30.)));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let sent = String::from_utf8(input.borrow().clone()).expect("ascii reports");
        let reports: Vec<&str> = sent
            .split("\x1b[<")
            .filter(|part| !part.is_empty())
            .collect();
        assert_eq!(reports.len(), 3, "{sent:?}");
        assert!(
            reports[0].starts_with("0;") && reports[0].ends_with('M'),
            "{sent:?}"
        );
        assert!(
            reports[1].starts_with("32;") && reports[1].ends_with('M'),
            "{sent:?}"
        );
        assert!(
            reports[2].starts_with("0;") && reports[2].ends_with('m'),
            "{sent:?}"
        );
        assert!(
            !view.read_with(cx, |view, _| view.emulator().has_selection()),
            "xterm.js forwards the drag to the program rather than selecting"
        );
    }
}
