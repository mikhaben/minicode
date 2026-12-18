use gpui::{
    AppContext, ClipboardItem, Context, Entity, EntityInputHandler, Focusable, InteractiveElement,
    IntoElement, Modifiers, MouseButton, MouseDownEvent, ParentElement, Pixels, Render, Styled,
    TestAppContext, VisualTestContext, Window, black, div, point, px,
};
use minicode_ui::field::{self, Direction, Field, FieldColors, FieldEvent, FieldKind, Selection};

const LINE: f32 = 22.;

#[path = "field/glyphs.rs"]
mod glyphs;

struct Host {
    field: Entity<Field>,
    events: Vec<FieldEvent>,
    propagated_up: usize,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(400.))
            .text_size(px(14.))
            .line_height(px(LINE))
            .on_action(cx.listener(|host, _: &field::Up, _, _| host.propagated_up += 1))
            .child(
                div()
                    .debug_selector(|| "field".into())
                    .child(self.field.clone()),
            )
    }
}

fn open(kind: FieldKind, cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
    cx.update(|cx| {
        field::bind_keys(cx);
        cx.set_global(FieldColors {
            placeholder: black().opacity(0.4),
            selection: black().opacity(0.3),
            caret: black(),
        });
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let field = cx.new(|cx| Field::new(kind, cx));
        cx.subscribe(&field, |host: &mut Host, _, event, _| {
            host.events.push(*event)
        })
        .detach();
        Host {
            field,
            events: Vec::new(),
            propagated_up: 0,
        }
    });
    host.update_in(cx, |host, window, cx| {
        window.focus(&host.field.focus_handle(cx), cx);
    });
    cx.run_until_parked();
    (host, cx)
}

fn text(host: &Entity<Host>, cx: &mut VisualTestContext) -> String {
    host.update(cx, |host, cx| host.field.read(cx).text().to_owned())
}

fn submits(host: &Entity<Host>, cx: &mut VisualTestContext) -> usize {
    host.update(cx, |host, _| {
        host.events
            .iter()
            .filter(|event| **event == FieldEvent::Submit)
            .count()
    })
}

fn height(cx: &mut VisualTestContext) -> Pixels {
    cx.debug_bounds("field").expect("field bounds").size.height
}

mod ui {
    mod field {
        use super::super::*;

        #[gpui::test]
        fn enter_submits_and_shift_enter_breaks_the_line(cx: &mut TestAppContext) {
            let (host, cx) = open(FieldKind::MultiLine, cx);
            cx.simulate_input("hello");
            cx.simulate_keystrokes("shift-enter");
            cx.simulate_input("world");
            assert_eq!(submits(&host, cx), 0);
            cx.simulate_keystrokes("enter");
            assert_eq!(text(&host, cx), "hello\nworld");
            assert_eq!(submits(&host, cx), 1);
            assert!(host.update(cx, |host, _| host.events.contains(&FieldEvent::Changed)));
        }

        #[gpui::test]
        fn enter_during_an_ime_composition_does_not_submit(cx: &mut TestAppContext) {
            let (host, cx) = open(FieldKind::MultiLine, cx);
            let field = host.update(cx, |host, _| host.field.clone());
            field.update_in(cx, |field, window, cx| {
                field.replace_and_mark_text_in_range(None, "か", None, window, cx);
                field.replace_and_mark_text_in_range(None, "かん", None, window, cx);
            });
            cx.simulate_keystrokes("enter");
            assert_eq!(submits(&host, cx), 0);
            cx.run_until_parked();
            assert_eq!(
                cx.update(|window, _| window.painted_underlines().len()),
                1,
                "the marked text is underlined"
            );
            field.update_in(cx, |field, window, cx| {
                assert_eq!(field.marked_text_range(window, cx), Some(0..2));
                field.replace_text_in_range(None, "漢", window, cx);
            });
            cx.simulate_keystrokes("enter");
            assert_eq!(text(&host, cx), "漢");
            assert_eq!(submits(&host, cx), 1);
        }

        #[gpui::test]
        fn a_field_shorter_than_its_caret_line_holds_its_scroll_across_frames(
            cx: &mut TestAppContext,
        ) {
            let (host, cx) = open(FieldKind::MultiLine, cx);
            let field = host.update(cx, |host, _| host.field.clone());
            field.update(cx, |field, cx| {
                field.set_height_range(px(LINE - 0.4), px(LINE - 0.4), cx)
            });
            cx.simulate_input("hello");
            let caret_tops = (0..4)
                .map(|_| {
                    cx.update(|window, cx| {
                        window.refresh();
                        window.simulate_next_frame(cx);
                    });
                    field.update_in(cx, |field, window, cx| {
                        field
                            .bounds_for_range(5..5, Default::default(), window, cx)
                            .expect("caret bounds")
                            .top()
                    })
                })
                .collect::<Vec<_>>();
            assert!(
                caret_tops.windows(2).all(|pair| pair[0] == pair[1]),
                "the caret line stays put on every redraw: {caret_tops:?}"
            );
        }

        #[gpui::test]
        fn a_single_line_paste_flattens_newlines_and_undoes_in_one_step(cx: &mut TestAppContext) {
            let (host, cx) = open(FieldKind::SingleLine, cx);
            cx.simulate_input("x");
            cx.write_to_clipboard(ClipboardItem::new_string("a\r\nb\nc".into()));
            cx.simulate_keystrokes("cmd-v");
            assert_eq!(text(&host, cx), "xa b c");
            cx.simulate_keystrokes("cmd-z");
            assert_eq!(text(&host, cx), "x");
            cx.simulate_keystrokes("cmd-shift-z");
            assert_eq!(text(&host, cx), "xa b c");
            cx.simulate_keystrokes("up");
            assert_eq!(host.update(cx, |host, _| host.propagated_up), 1);
        }

        #[gpui::test]
        fn word_keys_move_select_copy_and_delete_by_word(cx: &mut TestAppContext) {
            let (host, cx) = open(FieldKind::SingleLine, cx);
            cx.simulate_input("alpha beta gamma");
            cx.simulate_keystrokes("alt-left alt-shift-left cmd-c");
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("beta ")
            );
            cx.simulate_keystrokes("backspace");
            assert_eq!(text(&host, cx), "alpha gamma");
            cx.simulate_keystrokes("cmd-right alt-backspace");
            assert_eq!(text(&host, cx), "alpha ");
            cx.simulate_keystrokes("cmd-a cmd-x");
            assert_eq!(text(&host, cx), "");
            cx.simulate_keystrokes("cmd-z");
            assert_eq!(text(&host, cx), "alpha ");
        }

        #[gpui::test]
        fn up_and_down_keep_the_goal_column_across_a_short_line(cx: &mut TestAppContext) {
            let (host, cx) = open(FieldKind::MultiLine, cx);
            cx.simulate_input("three");
            cx.simulate_keystrokes("shift-enter");
            cx.simulate_input("two");
            cx.simulate_keystrokes("shift-enter");
            cx.simulate_input("one!!");
            let head = |host: &Entity<Host>, cx: &mut VisualTestContext| {
                host.update(cx, |host, cx| host.field.read(cx).selection().head())
            };
            cx.simulate_keystrokes("up");
            assert_eq!(head(&host, cx), 9);
            cx.simulate_keystrokes("up");
            assert_eq!(head(&host, cx), 5);
            cx.simulate_keystrokes("up");
            assert_eq!(head(&host, cx), 0);
            cx.simulate_keystrokes("down down");
            assert_eq!(head(&host, cx), 10);
            cx.simulate_keystrokes("down");
            assert_eq!(head(&host, cx), 15);
        }

        #[gpui::test]
        fn the_multi_line_field_grows_to_its_cap(cx: &mut TestAppContext) {
            let (host, cx) = open(FieldKind::MultiLine, cx);
            host.update(cx, |host, cx| {
                host.field.update(cx, |field, cx| {
                    field.set_height_range(px(LINE), px(LINE * 3.), cx)
                });
            });
            cx.run_until_parked();
            assert_eq!(height(cx), px(LINE));
            cx.simulate_input("one");
            cx.simulate_keystrokes("shift-enter");
            cx.simulate_input("two");
            cx.run_until_parked();
            assert_eq!(height(cx), px(LINE * 2.));
            for _ in 0..5 {
                cx.simulate_keystrokes("shift-enter");
                cx.simulate_input("more");
            }
            cx.run_until_parked();
            assert_eq!(height(cx), px(LINE * 3.));
        }

        #[gpui::test]
        fn clicks_place_the_caret_and_select_words_and_lines(cx: &mut TestAppContext) {
            let (host, cx) = open(FieldKind::MultiLine, cx);
            cx.simulate_input("alpha beta");
            cx.simulate_keystrokes("shift-enter");
            cx.simulate_input("second line");
            cx.run_until_parked();
            let bounds = cx.debug_bounds("field").expect("field bounds");
            let first_row = bounds.origin + point(px(1.), px(LINE / 2.));
            let second_row = bounds.origin + point(px(1.), px(LINE * 1.5));
            let selection = |host: &Entity<Host>, cx: &mut VisualTestContext| {
                host.update(cx, |host, cx| host.field.read(cx).selection().range.clone())
            };
            cx.simulate_click(second_row, Modifiers::none());
            assert_eq!(selection(&host, cx), 11..11);
            cx.simulate_event(MouseDownEvent {
                position: first_row,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: 2,
                first_mouse: false,
            });
            assert_eq!(selection(&host, cx), 0..5);
            cx.simulate_event(MouseDownEvent {
                position: second_row,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: 3,
                first_mouse: false,
            });
            assert_eq!(selection(&host, cx), 11..22);
        }

        #[gpui::test]
        fn capture_mode_hides_the_caret(cx: &mut TestAppContext) {
            let (host, cx) = open(FieldKind::SingleLine, cx);
            cx.simulate_input("draft");
            cx.run_until_parked();
            let quads =
                |cx: &mut VisualTestContext| cx.update(|window, _| window.painted_quads().len());
            assert_eq!(quads(cx), 1, "the caret is the field's only quad");
            cx.update(|_, cx| minicode_ui::screenshot::enter_capture_mode(cx));
            host.update(cx, |host, cx| host.field.update(cx, |_, cx| cx.notify()));
            cx.run_until_parked();
            assert_eq!(quads(cx), 0);
        }

        #[gpui::test]
        fn select_keeps_a_backward_selection_so_shift_left_extends_its_head(
            cx: &mut TestAppContext,
        ) {
            let (host, cx) = open(FieldKind::SingleLine, cx);
            cx.simulate_input("hello world");
            host.update(cx, |host, cx| {
                host.field.update(cx, |field, cx| {
                    field.select(
                        Selection {
                            range: 6..11,
                            direction: Direction::Backward,
                        },
                        cx,
                    )
                })
            });
            cx.simulate_keystrokes("shift-left");
            let selection = host.update(cx, |host, cx| host.field.read(cx).selection().clone());
            assert_eq!(
                selection,
                Selection {
                    range: 5..11,
                    direction: Direction::Backward
                }
            );
        }

        #[gpui::test]
        fn a_disabled_field_takes_no_typing_paste_keys_or_submit_until_enabled(
            cx: &mut TestAppContext,
        ) {
            let (host, cx) = open(FieldKind::MultiLine, cx);
            cx.simulate_input("hi");
            let field = host.update(cx, |host, _| host.field.clone());
            field.update(cx, |field, cx| field.set_disabled(true, cx));
            cx.run_until_parked();
            cx.simulate_input("x");
            cx.write_to_clipboard(ClipboardItem::new_string("pasted".into()));
            cx.simulate_keystrokes("cmd-v backspace shift-enter enter");
            assert_eq!(text(&host, cx), "hi");
            assert_eq!(submits(&host, cx), 0);
            field.update(cx, |field, cx| field.set_disabled(false, cx));
            cx.run_until_parked();
            cx.simulate_input("!");
            assert_eq!(text(&host, cx), "hi!");
        }

        #[gpui::test]
        fn up_and_down_step_every_wrapped_visual_row_without_sticking_at_a_wrap_boundary(
            cx: &mut TestAppContext,
        ) {
            let (host, cx) = open(FieldKind::MultiLine, cx);
            let field = host.read_with(cx, |host, _| host.field.clone());
            let draft = concat!(
                "create second moc - i dont like overall this in chat orb animation with \"running\" (statuses), its simply take whole multiple lines row space\n",
                "maybe we can use creativity and show working state somehow different? like composer animation instead when working, or remove animation orb\n",
                "\n",
                "https://example.com/status/1"
            );
            field.update(cx, |field, cx| {
                field.set_height_range(px(LINE), px(LINE * 12.), cx);
                field.set_text(draft, cx);
            });
            cx.run_until_parked();
            let head = |cx: &mut VisualTestContext| {
                field.read_with(cx, |field, _| field.selection().head())
            };
            let caret_bounds = |at: usize, cx: &mut VisualTestContext| {
                field.update_in(cx, |field, window, cx| {
                    field
                        .bounds_for_range(at..at, Default::default(), window, cx)
                        .expect("caret bounds")
                })
            };
            let frame = field.read_with(cx, |field, _| field.text_bounds().expect("field bounds"));
            let total_rows = (f32::from(height(cx)) / LINE).round() as usize;
            assert!(
                total_rows >= 6,
                "both long lines wrap inside the 400px field: {total_rows} rows"
            );

            let empty_line = draft.find("\n\n").expect("empty line") + 1;
            field.update(cx, |field, cx| {
                field.select(Selection::caret(empty_line), cx)
            });
            cx.run_until_parked();
            let empty_row = ((f32::from(caret_bounds(head(cx), cx).top() - frame.top())) / LINE)
                .round() as usize;
            for expected_row in (0..empty_row).rev() {
                cx.simulate_keystrokes("up");
                cx.run_until_parked();
                let current = head(cx);
                let row = ((f32::from(caret_bounds(current, cx).top() - frame.top())) / LINE)
                    .round() as usize;
                assert_eq!(
                    row, expected_row,
                    "Up from column 0 visits wrapped row {expected_row} without skipping"
                );
            }
            for expected_row in 1..=empty_row {
                let before = head(cx);
                cx.simulate_keystrokes("down");
                cx.run_until_parked();
                let after = head(cx);
                assert_ne!(
                    after,
                    before,
                    "Down at wrapped row {} must move the caret",
                    expected_row - 1
                );
                let row = ((f32::from(caret_bounds(after, cx).top() - frame.top())) / LINE).round()
                    as usize;
                assert_eq!(row, expected_row);
            }

            cx.simulate_click(
                frame.origin + point(frame.size.width - px(1.), px(LINE * 0.5)),
                Modifiers::none(),
            );
            cx.run_until_parked();
            let row0_end = head(cx);
            assert_eq!(
                ((f32::from(caret_bounds(row0_end, cx).top() - frame.top())) / LINE).round()
                    as usize,
                0,
                "clicking the right end of visual row 0 keeps the caret on visual row 0"
            );
            for expected_row in 1..total_rows {
                let before = head(cx);
                cx.simulate_keystrokes("down");
                cx.run_until_parked();
                let after = head(cx);
                assert_ne!(
                    after,
                    before,
                    "Down from row {} moved the caret",
                    expected_row - 1
                );
                let row = ((f32::from(caret_bounds(after, cx).top() - frame.top())) / LINE).round()
                    as usize;
                assert_eq!(row, expected_row);
            }
        }
    }
}
