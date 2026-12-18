use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, EntityInputHandler, FocusHandle, Focusable, InteractiveElement,
    IntoElement, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement,
    PlatformInput, Render, Styled, TestAppContext, VisualTestContext, Window, black, div, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::a11y::{Control, Tree};
use minicode_ui::button::Button;
use minicode_ui::field::{self, FieldColors};
use minicode_ui::keycap::keystroke_label;
use minicode_ui::palette::{
    Palette, PaletteEvent, PaletteGroup, PaletteLook, PaletteRow, valid_highlights,
};
use minicode_ui::shortcut_field::{Reject, ShortcutEvent, ShortcutField, ShortcutLook};

struct Host<V: 'static> {
    view: Entity<V>,
}

struct Header;
impl Render for Header {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "palette-test-header".into())
            .h(px(28.))
            .child("Filters")
    }
}

#[gpui::test]
fn a_header_stays_between_the_search_and_rows_after_results_change(cx: &mut TestAppContext) {
    setup(cx);
    let (host, cx) = cx.add_window_view(|_, cx| {
        let header = cx.new(|_| Header);
        let view = cx.new(|cx| {
            let mut view = Palette::new(
                "header-search",
                "Search",
                PaletteLook::minibot(&minibot_tokens(MiniMode::Night)),
                cx,
            );
            view.set_header(Some(header.into()), cx);
            view.set_groups(
                vec![PaletteGroup {
                    title: None,
                    rows: vec![PaletteRow::new("first", "First")],
                }],
                cx,
            );
            view
        });
        Host { view }
    });
    cx.run_until_parked();
    let search = cx
        .debug_bounds("header-search-search")
        .expect("search field");
    let header = cx.debug_bounds("palette-test-header").expect("header");
    let first = cx
        .debug_bounds("header-search-row-0")
        .expect("first result");
    assert!(search.bottom() <= header.top());
    assert!(header.bottom() <= first.top());
    host.update(cx, |host, cx| {
        host.view.update(cx, |view, cx| {
            view.set_groups(
                vec![PaletteGroup {
                    title: None,
                    rows: vec![PaletteRow::new("second", "Second")],
                }],
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("palette-test-header").is_some());
    host.update(cx, |host, cx| {
        host.view.update(cx, |view, cx| view.set_header(None, cx))
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("palette-test-header").is_none());
}

impl<V: Render> Render for Host<V> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(900.)).h(px(700.)).child(self.view.clone())
    }
}

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        field::bind_keys(cx);
        cx.set_global(FieldColors {
            placeholder: black().opacity(0.4),
            selection: black().opacity(0.3),
            caret: black(),
        });
    });
}

type EventLog = Rc<RefCell<Vec<PaletteEvent>>>;

fn palette_host(
    cx: &mut TestAppContext,
) -> (Entity<Host<Palette>>, EventLog, &mut VisualTestContext) {
    setup(cx);
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    let (host, cx) = cx.add_window_view(move |_, cx| {
        let look = PaletteLook::minibot(&minibot_tokens(MiniMode::Night));
        let view = cx.new(|cx| {
            let mut palette = Palette::new("search", "Search", look, cx);
            palette.set_groups(
                vec![
                    PaletteGroup {
                        title: Some("Main thread".into()),
                        rows: vec![PaletteRow::new("a", "Alpha"), PaletteRow::new("b", "Beta")],
                    },
                    PaletteGroup {
                        title: Some("Side chats".into()),
                        rows: vec![PaletteRow::new("c", "Gamma")],
                    },
                ],
                cx,
            );
            palette
        });
        cx.subscribe(&view, move |_, _, event: &PaletteEvent, _| {
            log.borrow_mut().push(event.clone())
        })
        .detach();
        Host { view }
    });
    host.update_in(cx, |host, window, cx| {
        window.focus(&host.view.focus_handle(cx), cx)
    });
    cx.run_until_parked();
    (host, events, cx)
}

fn palette(cx: &mut TestAppContext) -> (EventLog, &mut VisualTestContext) {
    let (_, events, cx) = palette_host(cx);
    (events, cx)
}

struct Beside {
    root: FocusHandle,
    view: Entity<Palette>,
}

impl Render for Beside {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.root)
            .on_key_down(minicode_ui::focus::traverse)
            .w(px(900.))
            .h(px(700.))
            .child(Button::ghost("outside", "Outside"))
            .child(self.view.clone())
    }
}

fn beside_a_button(cx: &mut TestAppContext) -> (EventLog, &mut VisualTestContext) {
    setup(cx);
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    let (host, cx) = cx.add_window_view(move |_, cx| {
        let look = PaletteLook::minibot(&minibot_tokens(MiniMode::Night));
        let view = cx.new(|cx| {
            let mut palette = Palette::new("commands", "Search everything", look, cx);
            palette.set_names("Command Palette", Some("Commands".into()), cx);
            palette.set_groups(
                vec![PaletteGroup {
                    title: None,
                    rows: vec![PaletteRow::new("a", "Alpha"), PaletteRow::new("b", "Beta")],
                }],
                cx,
            );
            palette
        });
        cx.subscribe(&view, move |_, _, event: &PaletteEvent, _| {
            log.borrow_mut().push(event.clone())
        })
        .detach();
        Beside {
            root: cx.focus_handle(),
            view,
        }
    });
    host.update_in(cx, |host, window, cx| {
        window.focus(&host.view.focus_handle(cx), cx)
    });
    cx.run_until_parked();
    cx.simulate_a11y_activation();
    (events, cx)
}

fn tree(cx: &mut VisualTestContext) -> Tree {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .expect("a tree once a reader connects")
}

fn focused(cx: &mut VisualTestContext) -> String {
    tree(cx)
        .focused()
        .map(|control| control.name)
        .unwrap_or_default()
}

mod ui {
    mod palette {
        use super::super::*;

        #[gpui::test]
        fn down_from_a_groups_last_row_lands_on_the_next_groups_first(cx: &mut TestAppContext) {
            let (events, cx) = palette(cx);
            cx.simulate_keystrokes("down down enter");
            assert_eq!(
                *events.borrow(),
                vec![PaletteEvent::Submit(Some("c".into()))]
            );
        }

        #[gpui::test]
        fn down_from_the_last_row_wraps_to_the_first_and_escape_dismisses(cx: &mut TestAppContext) {
            let (events, cx) = palette(cx);
            cx.simulate_keystrokes("down down down enter up enter escape");
            assert_eq!(
                *events.borrow(),
                vec![
                    PaletteEvent::Submit(Some("a".into())),
                    PaletteEvent::Submit(Some("c".into())),
                    PaletteEvent::Dismiss,
                ]
            );
        }

        #[gpui::test]
        fn enter_on_empty_groups_emits_submit_without_a_key(cx: &mut TestAppContext) {
            let (host, events, cx) = palette_host(cx);
            host.update(cx, |host, cx| {
                host.view
                    .update(cx, |view, cx| view.set_groups(Vec::new(), cx));
            });
            cx.run_until_parked();
            cx.simulate_keystrokes("enter");
            assert_eq!(*events.borrow(), vec![PaletteEvent::Submit(None)]);
        }

        #[gpui::test]
        fn set_groups_with_active_relocates_selection_and_clamps_out_of_bounds(
            cx: &mut TestAppContext,
        ) {
            let (host, events, cx) = palette_host(cx);
            host.update(cx, |host, cx| {
                host.view.update(cx, |view, cx| {
                    view.set_groups_with_active(
                        vec![PaletteGroup {
                            title: None,
                            rows: vec![
                                PaletteRow::new("x", "Xray"),
                                PaletteRow::new("y", "Yankee"),
                                PaletteRow::new("z", "Zulu"),
                            ],
                        }],
                        2,
                        cx,
                    );
                });
            });
            cx.run_until_parked();
            assert_eq!(
                host.read_with(cx, |host, cx| host.view.read(cx).active()),
                2
            );
            cx.simulate_keystrokes("enter");
            assert_eq!(
                *events.borrow(),
                vec![PaletteEvent::Submit(Some("z".into()))]
            );

            events.borrow_mut().clear();
            host.update(cx, |host, cx| {
                host.view.update(cx, |view, cx| {
                    view.set_groups_with_active(
                        vec![PaletteGroup {
                            title: None,
                            rows: vec![PaletteRow::new("only", "Only")],
                        }],
                        9,
                        cx,
                    );
                });
            });
            cx.run_until_parked();
            assert_eq!(
                host.read_with(cx, |host, cx| host.view.read(cx).active()),
                0
            );
            cx.simulate_keystrokes("enter");
            assert_eq!(
                *events.borrow(),
                vec![PaletteEvent::Submit(Some("only".into()))]
            );
        }

        #[gpui::test]
        fn clicking_a_row_emits_pick_and_ignores_stale_rendered_keys(cx: &mut TestAppContext) {
            let (host, events, cx) = palette_host(cx);
            let at = cx.debug_bounds("search-row-0").expect("first row").center();
            cx.simulate_click(at, Modifiers::none());
            assert_eq!(*events.borrow(), vec![PaletteEvent::Pick("a".into())]);

            events.borrow_mut().clear();
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            host.update(cx, |host, cx| {
                host.view.update(cx, |view, cx| {
                    view.set_groups(
                        vec![PaletteGroup {
                            title: None,
                            rows: vec![PaletteRow::new("x", "Xray")],
                        }],
                        cx,
                    );
                });
            });
            cx.run_until_parked();
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            assert!(
                events.borrow().is_empty(),
                "releasing the mouse after row 0 changed from a to x must not pick x: {:?}",
                events.borrow()
            );

            cx.update(|window, cx| {
                host.update(cx, |host, cx| {
                    host.view.update(cx, |view, cx| {
                        view.set_groups(
                            vec![PaletteGroup {
                                title: None,
                                rows: vec![PaletteRow::new("y", "Yankee")],
                            }],
                            cx,
                        );
                    });
                });
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position: at,
                        modifiers: Modifiers::none(),
                        button: MouseButton::Left,
                        click_count: 1,
                        first_mouse: false,
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position: at,
                        modifiers: Modifiers::none(),
                        button: MouseButton::Left,
                        click_count: 1,
                    }),
                    cx,
                );
            });
            assert!(
                events.borrow().is_empty(),
                "clicking a stale rendered hitbox before repaint must not pick the replacement key: {:?}",
                events.borrow()
            );

            cx.run_until_parked();
            let refreshed_at = cx
                .debug_bounds("search-row-0")
                .expect("yankee row")
                .center();
            cx.simulate_click(refreshed_at, Modifiers::none());
            assert_eq!(*events.borrow(), vec![PaletteEvent::Pick("y".into())]);
        }

        #[gpui::test]
        fn ime_composition_suppresses_enter_submit_and_row_pick(cx: &mut TestAppContext) {
            let (host, events, cx) = palette_host(cx);
            let at = cx.debug_bounds("search-row-0").expect("first row").center();
            host.update_in(cx, |host, window, cx| {
                let field = host.view.read(cx).field().clone();
                field.update(cx, |field, cx| {
                    field.replace_and_mark_text_in_range(None, "nihon", None, window, cx);
                });
            });
            cx.run_until_parked();
            events.borrow_mut().clear();

            cx.simulate_keystrokes("enter");
            cx.simulate_click(at, Modifiers::none());
            assert!(
                events.borrow().is_empty(),
                "IME composition must block both Enter submit and row pick: {:?}",
                events.borrow()
            );

            host.update_in(cx, |host, window, cx| {
                let field = host.view.read(cx).field().clone();
                field.update(cx, |field, cx| field.unmark_text(window, cx));
            });
            cx.run_until_parked();
            cx.simulate_keystrokes("enter");
            cx.simulate_click(at, Modifiers::none());
            assert_eq!(
                *events.borrow(),
                vec![
                    PaletteEvent::Submit(Some("a".into())),
                    PaletteEvent::Pick("a".into()),
                ]
            );
        }

        #[gpui::test]
        fn a_named_palette_is_a_combobox_over_its_named_list(cx: &mut TestAppContext) {
            let (_, cx) = beside_a_button(cx);
            let controls = tree(cx).controls();
            for control in [
                Control::new("ComboBox", "Command Palette"),
                Control::new("ListBox", "Commands"),
                Control::new("ListBoxOption", "Alpha"),
            ] {
                assert!(controls.contains(&control), "{control:?} in {controls:?}");
            }
        }

        #[gpui::test]
        fn tab_walks_the_field_and_rows_and_never_leaves_the_palette(cx: &mut TestAppContext) {
            let (events, cx) = beside_a_button(cx);
            let mut visited = Vec::new();
            for _ in 0..4 {
                cx.simulate_keystrokes("tab");
                visited.push(focused(cx));
            }
            assert_eq!(visited, ["Alpha", "Beta", "Command Palette", "Alpha"]);
            cx.simulate_keystrokes("shift-tab shift-tab");
            assert_eq!(focused(cx), "Beta");
            cx.simulate_keystrokes("enter");
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: Keystroke::parse("enter").expect("enter parses"),
            });
            cx.run_until_parked();
            assert_eq!(*events.borrow(), vec![PaletteEvent::Pick("b".into())]);
        }

        #[test]
        fn a_highlight_inside_a_multi_byte_label_keeps_only_whole_characters() {
            let label = "naïve café";
            let accented = 2..4;
            assert_eq!(&label[accented.clone()], "ï");
            assert_eq!(
                valid_highlights(label, &[accented.clone(), 3..5, 9..40, 4..4]),
                vec![accented]
            );
        }

        #[test]
        fn cmd_shift_p_reads_with_mac_marks_and_words_elsewhere() {
            let keystroke = Keystroke::parse("cmd-shift-p").expect("a keystroke");
            assert_eq!(keystroke_label(&keystroke, true), "⌘⇧P");
            let keystroke = Keystroke::parse("ctrl-alt-enter").expect("a keystroke");
            assert_eq!(keystroke_label(&keystroke, false), "Ctrl+Alt+↵");
        }

        #[gpui::test]
        fn recording_a_claimed_chord_keeps_the_old_chord(cx: &mut TestAppContext) {
            setup(cx);
            let events = Rc::new(RefCell::new(Vec::new()));
            let log = events.clone();
            let (host, cx) = cx.add_window_view(move |_, cx| {
                let look = ShortcutLook::minibot(&minibot_tokens(MiniMode::Day));
                let view = cx.new(|cx| {
                    ShortcutField::new(
                        "chord",
                        Keystroke::parse("cmd-k").ok(),
                        look,
                        |keystroke| match keystroke.key.as_str() {
                            "j" => Err(Reject::Conflict("Toggle terminal".into())),
                            "q" => Err(Reject::Reserved),
                            _ => Ok(()),
                        },
                        cx,
                    )
                });
                cx.subscribe(&view, move |_, _, event: &ShortcutEvent, _| {
                    log.borrow_mut().push(event.clone())
                })
                .detach();
                Host { view }
            });
            cx.run_until_parked();
            let at = cx.debug_bounds("chord").expect("field").center();
            cx.simulate_click(at, Modifiers::none());
            cx.run_until_parked();
            cx.simulate_keystrokes("cmd-j shift");
            let field = host.update(cx, |host, _| host.view.clone());
            let current = field.read_with(cx, |field, _| field.current().cloned());
            assert_eq!(current.map(|k| k.unparse()).as_deref(), Some("cmd-k"));
            cx.simulate_keystrokes("cmd-l");
            let current = field.read_with(cx, |field, _| field.current().cloned());
            assert_eq!(current.map(|k| k.unparse()).as_deref(), Some("cmd-l"));
            assert_eq!(events.borrow().len(), 2);
            assert_eq!(
                events.borrow()[0],
                ShortcutEvent::Reject(Reject::Conflict("Toggle terminal".into()))
            );
        }

        #[test]
        fn macos_forward_delete_with_its_function_flag_still_reads_as_a_bare_key() {
            let bare = |text: &str| {
                minicode_ui::shortcut_field::bare(&Keystroke::parse(text).expect(text))
            };
            assert!(bare("fn-delete"));
            assert!(bare("backspace"));
            assert!(!bare("shift-delete"));
            assert!(!bare("cmd-backspace"));
            assert!(!bare("alt-delete"));
        }

        #[gpui::test]
        fn focusing_a_recorder_previews_modifiers_and_delete_disables_while_tab_escapes(
            cx: &mut TestAppContext,
        ) {
            struct RecorderHost(Entity<ShortcutField>);
            impl Render for RecorderHost {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    div()
                        .on_key_down(minicode_ui::focus::traverse)
                        .child(self.0.clone())
                        .child(Button::ghost("after-recorder", "After recorder"))
                }
            }
            setup(cx);
            cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
            let events = Rc::new(RefCell::new(Vec::new()));
            let log = events.clone();
            let (host, cx) = cx.add_window_view(move |_, cx| {
                let view = cx.new(|cx| {
                    let mut field = ShortcutField::new(
                        "aliases",
                        Keystroke::parse("cmd-f").ok(),
                        ShortcutLook::minibot(&minibot_tokens(MiniMode::Day)),
                        |_| Ok(()),
                        cx,
                    );
                    field.set_label("Change Find shortcut");
                    field.set_display(Some("⌘F, F3".into()), cx);
                    field
                });
                cx.subscribe(&view, move |_, _, event: &ShortcutEvent, _| {
                    log.borrow_mut().push(event.clone())
                })
                .detach();
                RecorderHost(view)
            });
            cx.run_until_parked();
            let field = host.update(cx, |host, _| host.0.clone());
            assert_eq!(
                field.read_with(cx, |field, _| field.display_value().to_string()),
                "⌘F, F3"
            );
            cx.update(|window, cx| {
                window.activate_window();
                field.focus_handle(cx).focus(window, cx);
            });
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            assert!(field.read_with(cx, |field, _| field.is_recording()));
            cx.simulate_a11y_activation();
            assert_eq!(focused(cx), "Change Find shortcut");
            cx.simulate_event(gpui::ModifiersChangedEvent {
                modifiers: Modifiers {
                    platform: true,
                    ..Modifiers::none()
                },
                capslock: Default::default(),
            });
            cx.run_until_parked();
            assert_eq!(
                field.read_with(cx, |field, _| field.display_value().to_string()),
                if cfg!(target_os = "macos") {
                    "⌘"
                } else {
                    "Super+"
                }
            );
            cx.simulate_keystrokes("tab");
            assert!(!field.read_with(cx, |field, _| field.is_recording()));
            assert_eq!(focused(cx), "After recorder");
            assert!(events.borrow().is_empty());
            let at = cx.debug_bounds("aliases").expect("recorder").center();
            cx.simulate_click(at, Modifiers::none());
            cx.simulate_keystrokes("fn-delete");
            assert_eq!(*events.borrow(), [ShortcutEvent::Disable]);
            assert_eq!(
                field.read_with(cx, |field, _| field.display_value().to_string()),
                "Disabled"
            );
            assert!(field.read_with(cx, |field, _| field.current().is_none()));
        }
    }
}
