use super::*;
use gpui::{FocusHandle, Modifiers, Pixels, TestAppContext};
use minicode_app_core::testing::keyboard::tab_activate;

struct Host {
    focus: FocusHandle,
    message: String,
    width: f32,
}

#[gpui::test]
fn an_icon_uses_the_labels_line_when_the_label_starts_at_a_wrap(cx: &mut TestAppContext) {
    type Origin = (gpui::Point<Pixels>, Pixels);
    struct Wrapped(std::rc::Rc<std::cell::RefCell<Option<Origin>>>);
    impl Render for Wrapped {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let text = StyledText::new("hello label").with_gaps(vec![TextGap {
                at: 6,
                width: px(20.),
                opens: true,
            }]);
            let layout = text.layout().clone();
            let seen = self.0.clone();
            div()
                .w(px(70.))
                .text_size(px(16.))
                .relative()
                .child(text)
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, _, _| {
                            let origin =
                                link_label_origin(&layout, "hello label", 6).expect("label origin");
                            *seen.borrow_mut() =
                                Some((origin - layout.bounds().origin, layout.line_height()));
                        },
                    )
                    .absolute()
                    .size_full(),
                )
        }
    }
    let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
    let (_, cx) = cx.add_window_view(|_, _| Wrapped(seen.clone()));
    minicode_launch::testing::render_frame(cx);
    let (origin, line_height) = seen.borrow().expect("painted label geometry");
    assert_eq!(
        origin.y, line_height,
        "the icon follows the label to the second line"
    );
    assert!(origin.x >= px(20.), "the new line includes the icon gap");
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .w(px(self.width))
            .on_key_down(minicode_ui::focus::traverse)
            .child(LinkedText {
                id: "synthetic-user-preview".into(),
                message: parse_user_message_link(&self.message).expect("link"),
                metadata: std::collections::HashMap::from([(
                    parse_user_message_link(&self.message)
                        .expect("link")
                        .link
                        .url,
                    Some(LinkMeta {
                        title: Some("Example title".into()),
                        ..Default::default()
                    }),
                )]),
                look: LinkTextLook::Minicode(std::rc::Rc::new(*minicode_ui::theme(cx))),
                open: std::rc::Rc::new(|url, _, cx| cx.open_url(url)),
                marks: None,
                highlights: Default::default(),
            })
    }
}

#[gpui::test]
fn every_link_in_a_user_message_has_its_own_click_target(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ))
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Host { focus, message: "See https://example.invalid/one, https://reddit.com/r/rust\nhttps://docs.anthropic.com/start after.".into(), width: 500. }
    });
    for (name, url) in [
        ("Example title", "https://example.invalid/one"),
        ("reddit.com", "https://reddit.com/r/rust"),
        ("docs.anthropic.com", "https://docs.anthropic.com/start"),
    ] {
        crate::settings::view::control_tests::click_role(cx, "Link", &format!("Open {name}"));
        assert_eq!(cx.opened_url().as_deref(), Some(url));
    }
}

#[gpui::test]
fn a_generic_user_link_is_keyboard_reachable_and_its_icon_but_not_the_surrounding_text_opens_it(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ))
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Host {
            focus,
            message: "Before https://example.invalid/page after.".into(),
            width: 500.,
        }
    });
    cx.simulate_a11y_activation();
    for key in ["enter", "space"] {
        tab_activate(cx, "Link", "Open Example title", key);
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://example.invalid/page")
        );
    }
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("frame")
            .measurements()
    });
    let link = controls
        .iter()
        .find(|control| control.control.name == "Open Example title")
        .expect("link");
    let [x, y, _, height] = link.bounds;
    cx.update(|_, cx| cx.open_url("https://example.invalid/sentinel"));
    let paragraph = cx
        .debug_bounds("synthetic-user-preview-link")
        .expect("message");
    cx.simulate_click(
        point(paragraph.left() + px(2.), paragraph.center().y),
        Modifiers::none(),
    );
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.invalid/sentinel")
    );
    cx.simulate_click(
        point(px(x as f32) + px(2.), px((y + height / 2.) as f32)),
        Modifiers::none(),
    );
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.invalid/page"),
        "the favicon is inside the link"
    );
}

#[gpui::test]
fn a_user_link_on_a_later_line_keeps_its_icon_inside_the_message_on_that_line(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ))
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Host {
            focus,
            message:
                "one\n\nthe third line is the longest of them\nhttps://example.invalid/page\nafter"
                    .into(),
            width: 500.,
        }
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("frame")
            .measurements()
    });
    let link = controls
        .iter()
        .find(|control| control.control.name == "Open Example title")
        .expect("link");
    let [x, y, _, height] = link.bounds;
    let message = cx
        .debug_bounds("synthetic-user-preview-link")
        .expect("message");
    let line = message.size.height / 5.;
    assert!(
        px(x as f32) >= message.left() - px(0.5),
        "the icon starts at {x}, left of the message at {:?}",
        message.left()
    );
    let centre = px((y + height / 2.) as f32) - message.top();
    assert!(
        centre > line * 3. && centre < line * 4.,
        "the link sits on the fourth of five lines, not at {centre:?} of {:?}",
        message.size.height
    );
}

#[gpui::test]
fn a_user_link_wrapped_anywhere_in_a_long_later_line_keeps_its_icon_inside_the_message(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ))
    });
    for words in 0..24 {
        let message = format!(
            "hey there\n\n1 - {}https://example.invalid/page and more words after it\nlast",
            "word ".repeat(words)
        );
        let (_, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Host {
                focus,
                message: message.clone(),
                width: 220.,
            }
        });
        cx.simulate_a11y_activation();
        minicode_launch::testing::render_frame(cx);
        let controls = cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("frame")
                .measurements()
        });
        let link = controls
            .iter()
            .find(|control| control.control.name == "Open Example title")
            .expect("link");
        let [x, _, width, _] = link.bounds;
        let shown = cx
            .debug_bounds("synthetic-user-preview-link")
            .expect("message");
        assert!(
            px(x as f32) >= shown.left() - px(0.5)
                && px((x + width) as f32) <= shown.right() + px(0.5),
            "{words} words before the link: the link spans {x}..{} outside {:?}..{:?}",
            x + width,
            shown.left(),
            shown.right()
        );
    }
}

#[gpui::test]
fn activating_a_github_user_link_closes_its_preview_before_opening_the_url(
    cx: &mut TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let url = "https://github.com/synthetic/repo/pull/42";
    let linked = minicode_display::github::parse_github_work_item_url(url).expect("work item");
    let (preview, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        GithubPreview::new(
            linked,
            "/synthetic".into(),
            fixture.machine.clone(),
            StatusReads::default(),
            cx,
        )
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, cx| window.focus_next(cx));
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.update(|window, cx| preview.read(cx).test_focus(window)),
        "the chip has keyboard focus"
    );
    let has_preview = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("frame")
                .controls()
                .iter()
                .any(|control| control.role == "Tooltip" && control.name == "GitHub work item")
        })
    };
    assert!(has_preview(cx), "focus shows the work-item tooltip");
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("Enter"),
    });
    minicode_launch::testing::render_frame(cx);
    assert_eq!(cx.opened_url().as_deref(), Some(url));
    assert!(
        !has_preview(cx),
        "activation dismisses the preview before leaving for the browser"
    );
}

#[gpui::test]
fn blurring_a_github_user_link_hides_its_preview_even_when_the_pointer_stays_over_it(
    cx: &mut TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let linked = minicode_display::github::parse_github_work_item_url(
        "https://github.com/synthetic/repo/pull/42",
    )
    .expect("work item");
    let (preview, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        GithubPreview::new(
            linked,
            "/synthetic".into(),
            fixture.machine.clone(),
            StatusReads::default(),
            cx,
        )
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, cx| window.focus_next(cx));
    minicode_launch::testing::render_frame(cx);
    let chip = cx.debug_bounds("github-work-item-chip").expect("chip");
    cx.simulate_mouse_move(chip.center(), None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(220));
    cx.run_until_parked();
    assert!(
        preview.read_with(cx, |preview, _| preview.test_hovered()),
        "the hover delay completed"
    );
    cx.update(|window, cx| window.blur(cx));
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("frame")
            .controls()
    });
    assert!(
        !controls
            .iter()
            .any(|control| control.role == "Tooltip" && control.name == "GitHub work item"),
        "blur immediately hides the preview without waiting for pointer leave"
    );
}

struct ChipHost {
    message: &'static str,
    preview: Entity<GithubPreview>,
}

impl Render for ChipHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(320.))
            .text_step(minicode_ui::type_scale::PX_14)
            .child(
                div()
                    .debug_selector(|| "plain-line".into())
                    .child("please look"),
            )
            .child(
                div()
                    .debug_selector(|| "chip-message".into())
                    .child(LinkedText {
                        id: "synthetic-chip-message".into(),
                        message: parse_user_message_link(self.message).expect("link"),
                        metadata: std::collections::HashMap::from([(
                            self.preview.read(cx).test_url().to_owned(),
                            Some(LinkMeta {
                                github: Some(self.preview.clone()),
                                ..Default::default()
                            }),
                        )]),
                        look: LinkTextLook::Minicode(std::rc::Rc::new(*minicode_ui::theme(cx))),
                        open: std::rc::Rc::new(|url, _, cx| cx.open_url(url)),
                        marks: None,
                        highlights: Default::default(),
                    }),
            )
    }
}

#[gpui::test]
fn github_chips_survive_other_links_in_either_order_and_repeat_as_a_readable_link(
    cx: &mut TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    for message in [
        "https://example.invalid/spec then https://github.com/synthetic/repo/pull/42",
        "https://github.com/synthetic/repo/pull/42 then https://example.invalid/spec",
        "https://github.com/synthetic/repo/pull/42 then https://github.com/synthetic/repo/pull/42",
    ] {
        let (_, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            ChipHost {
                message,
                preview: cx.new(|cx| {
                    GithubPreview::new(
                        minicode_display::github::parse_github_work_item_url(
                            "https://github.com/synthetic/repo/pull/42",
                        )
                        .expect("work item"),
                        "/synthetic".into(),
                        fixture.machine.clone(),
                        StatusReads::default(),
                        cx,
                    )
                }),
            }
        });
        minicode_launch::testing::render_frame(cx);
        assert!(
            cx.debug_bounds("github-work-item-chip").is_some(),
            "{message}: one work-item chip"
        );
        let (label, url) = if message.contains("example.invalid") {
            ("Open example.invalid", "https://example.invalid/spec")
        } else {
            (
                "Open github.com/synthetic/repo/pull/42",
                "https://github.com/synthetic/repo/pull/42",
            )
        };
        crate::settings::view::control_tests::click_role(cx, "Link", label);
        assert_eq!(cx.opened_url().as_deref(), Some(url));
    }
}

#[gpui::test]
fn a_message_starting_with_a_pull_request_chip_has_no_space_above_the_chip(
    cx: &mut TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    for (message, lines, chip_line) in [
        (
            "https://github.com/synthetic/repo/pull/42 please look",
            1.,
            0.,
        ),
        (
            "https://github.com/synthetic/repo/pull/42\nplease look",
            2.,
            0.,
        ),
        (
            "see\nhttps://github.com/synthetic/repo/pull/42 please look",
            2.,
            1.,
        ),
    ] {
        let linked = minicode_display::github::parse_github_work_item_url(
            "https://github.com/synthetic/repo/pull/42",
        )
        .expect("work item");
        let machine = fixture.machine.clone();
        let (_, cx) = cx.add_window_view(|_, cx| ChipHost {
            message,
            preview: cx.new(|cx| {
                GithubPreview::new(
                    linked,
                    "/synthetic".into(),
                    machine,
                    StatusReads::default(),
                    cx,
                )
            }),
        });
        minicode_launch::testing::render_frame(cx);
        let line = cx.debug_bounds("plain-line").expect("plain line");
        let shown = cx.debug_bounds("chip-message").expect("message");
        let chip = cx.debug_bounds("github-work-item-chip").expect("chip");
        let within_a_pixel = |actual: Pixels, expected: Pixels| (actual - expected).abs() <= px(1.);
        assert!(
            within_a_pixel(shown.size.height, line.size.height * lines),
            "{message:?} is {lines} text lines tall, not {:?}",
            shown.size.height
        );
        assert!(
            within_a_pixel(
                chip.center().y - shown.top(),
                line.size.height * (chip_line + 0.5)
            ),
            "{message:?} centres its chip on text line {chip_line}, not at {:?}",
            chip.center().y - shown.top()
        );
    }
}
