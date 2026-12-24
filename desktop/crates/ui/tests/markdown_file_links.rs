use std::{cell::RefCell, rc::Rc};

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, TestAppContext, VisualTestContext, Window, div, px,
};
use minicode_markdown::Document;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::{
    a11y::Tree,
    code_block::CodePath,
    markdown::{Markdown, MarkdownLook},
};

type Menus = Rc<RefCell<Vec<CodePath>>>;
struct Host(
    Rc<RefCell<Vec<CodePath>>>,
    gpui::FocusHandle,
    Menus,
    &'static str,
);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let paths = self.0.clone();
        let menus = self.2.clone();
        div()
            .id("file-links-host")
            .track_focus(&self.1)
            .w(px(480.))
            .on_key_down(minicode_ui::focus::traverse)
            .child(
                Markdown::new(
                    "inline-paths",
                    Document::new(self.3).blocks().to_vec(),
                    Rc::new(MarkdownLook::minicode(
                        &derive_theme(&DEFAULT_APPEARANCE),
                        "Menlo",
                    )),
                )
                .link_root(Some("/synthetic"), None)
                .on_path_menu(move |path, _, _, _| menus.borrow_mut().push(path.clone()))
                .on_code_path(move |path, _, _| paths.borrow_mut().push(path.clone())),
            )
    }
}

fn frame(cx: &mut VisualTestContext) -> Tree {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .expect("accessible frame")
}

fn press(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).expect("key"),
    });
}

#[gpui::test]
fn bare_prose_links_share_markdown_controls_without_linking_urls_in_code(cx: &mut TestAppContext) {
    let paths = Rc::new(RefCell::new(Vec::new()));
    let captured = paths.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Host(captured, focus, Menus::default(),
            "https://example.invalid/plain. **/Users/synthetic/demo/index.html**, /compact `https://example.invalid/code`\n\n```text\nhttps://example.invalid/fence\n/synthetic/fence.txt\n```\n\n[Authored](https://example.invalid/authored)")
    });
    cx.simulate_a11y_activation();
    let names: Vec<_> = frame(cx)
        .controls()
        .into_iter()
        .filter(|control| control.role == "Link")
        .map(|control| control.name)
        .collect();
    assert_eq!(
        names,
        [
            "/Users/synthetic/demo/index.html",
            "Authored",
            "https://example.invalid/plain"
        ]
    );
    press(cx, "tab");
    assert_eq!(
        frame(cx).focused().expect("bare URL").name,
        "https://example.invalid/plain"
    );
    press(cx, "enter");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.invalid/plain")
    );
    press(cx, "tab");
    assert_eq!(
        frame(cx).focused().expect("bare path").name,
        "/Users/synthetic/demo/index.html"
    );
    press(cx, "enter");
    assert_eq!(
        *paths.borrow(),
        [CodePath {
            path: "/Users/synthetic/demo/index.html".into(),
            line: None
        }]
    );
}

#[gpui::test]
fn inferred_inline_file_controls_are_distinct_keyboard_links_with_resolved_locations(
    cx: &mut TestAppContext,
) {
    let paths = Rc::new(RefCell::new(Vec::new()));
    let captured = paths.clone();
    let menus = Menus::default();
    let captured_menus = menus.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Host(
            captured,
            focus,
            captured_menus,
            "Open `src/main.rs:12` and `README.md`, not `not a filename`.",
        )
    });
    cx.simulate_a11y_activation();
    let names: Vec<_> = frame(cx)
        .controls()
        .into_iter()
        .filter(|control| control.role == "Link")
        .map(|control| control.name)
        .collect();
    assert_eq!(names, ["README.md", "src/main.rs:12"]);
    press(cx, "tab");
    assert_eq!(
        frame(cx).focused().expect("first link").name,
        "src/main.rs:12"
    );
    press(cx, "enter");
    assert_eq!(
        *paths.borrow(),
        [CodePath {
            path: "/synthetic/src/main.rs".into(),
            line: Some(12)
        }]
    );
    press(cx, "tab");
    assert_eq!(frame(cx).focused().expect("second link").name, "README.md");
    press(cx, "space");
    assert_eq!(
        paths.borrow().last(),
        Some(&CodePath {
            path: "/synthetic/README.md".into(),
            line: None
        })
    );
    press(cx, "shift-f10");
    assert_eq!(
        menus.borrow().last(),
        Some(&CodePath {
            path: "/synthetic/README.md".into(),
            line: None
        })
    );
    let control = frame(cx)
        .measurements()
        .into_iter()
        .find(|node| node.control.role == "Link" && node.control.name == "src/main.rs:12")
        .expect("first chip");
    let [x, y, width, height] = control.bounds;
    cx.simulate_mouse_down(
        gpui::point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    assert_eq!(
        menus.borrow().last(),
        Some(&CodePath {
            path: "/synthetic/src/main.rs".into(),
            line: Some(12)
        })
    );
    assert_eq!(menus.borrow().len(), 2);
    assert_eq!(
        paths.borrow().len(),
        2,
        "context invocation never opens the file"
    );
}

#[gpui::test]
fn explicit_web_and_formatted_file_anchors_share_keyboard_controls_and_only_files_get_a_menu(
    cx: &mut TestAppContext,
) {
    let paths = Rc::new(RefCell::new(Vec::new()));
    let captured = paths.clone();
    let menus = Menus::default();
    let captured_menus = menus.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Host(captured, focus, captured_menus, "[Docs](https://example.invalid/docs), [the **entry**](src/main.rs#L12), [Mail](mailto:synthetic@example.invalid).")
    });
    cx.simulate_a11y_activation();
    press(cx, "tab");
    assert_eq!(frame(cx).focused().expect("web link").name, "Docs");
    press(cx, "enter");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.invalid/docs")
    );
    press(cx, "shift-f10");
    assert!(
        menus.borrow().is_empty(),
        "web anchors have no app-owned file menu"
    );
    press(cx, "tab");
    assert_eq!(
        frame(cx).focused().expect("formatted link").name,
        "the entry"
    );
    press(cx, "space");
    let expected = CodePath {
        path: "/synthetic/src/main.rs".into(),
        line: Some(12),
    };
    assert_eq!(&*paths.borrow(), std::slice::from_ref(&expected));
    press(cx, "shift-f10");
    assert_eq!(&*menus.borrow(), &[expected]);
    press(cx, "tab");
    assert_eq!(frame(cx).focused().expect("inert anchor").name, "Mail");
    press(cx, "enter");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.invalid/docs")
    );
    assert_eq!(paths.borrow().len(), 1);
}

#[gpui::test]
fn a_markdown_anchor_is_clickable_on_both_sides_of_a_hard_line_break(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Host(
            Rc::default(),
            focus,
            Rc::default(),
            "[First\\\nSecond](https://example.invalid/multiline)",
        )
    });
    cx.simulate_a11y_activation();
    let _ = frame(cx);
    let paragraph = cx.debug_bounds("markdown-block-0").expect("two-line link");
    cx.simulate_click(
        gpui::point(paragraph.left() + px(8.), paragraph.bottom() - px(5.)),
        gpui::Modifiers::none(),
    );
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.invalid/multiline"),
        "the second line belongs to the same link"
    );
}

struct WebLinkHost(Rc<RefCell<Vec<String>>>);

impl Render for WebLinkHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let copied = self.0.clone();
        let opened = self.0.clone();
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        div().w(px(480.)).child(
            Markdown::new("web-menu", Document::new("The app is at https://localhost:4320, with [Docs](https://example.invalid/docs).").blocks().to_vec(),
                Rc::new(MarkdownLook::minicode(&theme, "Menlo")))
                .web_context_menu()
                .on_copy(move |url, _, _| copied.borrow_mut().push(format!("copy:{url}")))
                .on_link(move |url, _, _| opened.borrow_mut().push(format!("open:{url}"))),
        )
    }
}

#[gpui::test]
fn secondary_click_opens_web_link_actions_without_opening_the_browser(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        WebLinkHost(calls.clone())
    });
    cx.simulate_a11y_activation();
    for (name, action, expected) in [
        (
            "https://localhost:4320",
            "Copy link",
            "copy:https://localhost:4320",
        ),
        ("Docs", "Open link", "open:https://example.invalid/docs"),
    ] {
        let link = frame(cx)
            .measurements()
            .into_iter()
            .find(|node| node.control.role == "Link" && node.control.name == name)
            .expect("web link");
        let [x, y, width, height] = link.bounds;
        let position = gpui::point(px((x + width / 2.) as f32), px((y + height / 2.) as f32));
        let before = calls.borrow().len();
        cx.simulate_mouse_down(position, gpui::MouseButton::Right, gpui::Modifiers::none());
        cx.simulate_mouse_up(position, gpui::MouseButton::Right, gpui::Modifiers::none());
        assert_eq!(
            calls.borrow().len(),
            before,
            "secondary click opened the link"
        );
        let menu = frame(cx)
            .measurements()
            .into_iter()
            .find(|node| node.control.name == action)
            .expect("link action");
        let [x, y, width, height] = menu.bounds;
        cx.simulate_click(
            gpui::point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
            gpui::Modifiers::none(),
        );
        assert_eq!(calls.borrow().last().map(String::as_str), Some(expected));
        assert!(
            !frame(cx)
                .controls()
                .iter()
                .any(|control| control.name == "Copy link"),
            "the menu did not dismiss"
        );
    }
}

struct ClippedLinksHost {
    document: Document,
    scroll: gpui::ScrollHandle,
    focus: gpui::FocusHandle,
    opened: Rc<RefCell<Vec<String>>>,
}

impl Render for ClippedLinksHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let opened_url = self.opened.clone();
        let opened_path = self.opened.clone();
        div()
            .id("clipped-links-root")
            .track_focus(&self.focus)
            .on_key_down(minicode_ui::focus::traverse)
            .w(px(520.))
            .h(px(160.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                Markdown::new(
                    "clipped-links",
                    self.document.blocks().to_vec(),
                    Rc::new(MarkdownLook::minicode(
                        &derive_theme(&DEFAULT_APPEARANCE),
                        "Menlo",
                    )),
                )
                .link_root(Some("/synthetic"), None)
                .on_link(move |url, _, _| opened_url.borrow_mut().push(url.to_owned()))
                .on_inline_code_path(move |path, _, _| {
                    opened_path.borrow_mut().push(path.path.clone())
                }),
            )
    }
}

#[gpui::test]
fn clipped_offscreen_links_build_no_overlays_while_visible_and_focused_links_stay_active(
    cx: &mut TestAppContext,
) {
    let paragraphs = (0..40)
        .map(|i| {
            format!(
                "Paragraph {i:02} references `src/mod_{i:02}.rs:12` and `src/alt_{i:02}.rs:34` plus [docs {i:02}](https://example.invalid/p/{i:02})."
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let opened = Rc::new(RefCell::new(Vec::new()));
    let captured = opened.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        window.activate_window();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        ClippedLinksHost {
            document: Document::new(&paragraphs),
            scroll: gpui::ScrollHandle::new(),
            focus,
            opened: captured,
        }
    });
    cx.simulate_a11y_activation();
    cx.run_until_parked();

    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    let overlays = gpui::frame_stats::take()
        .counters
        .iter()
        .find_map(|(name, value)| (*name == "markdown link overlays built").then_some(*value))
        .unwrap_or(0);
    assert!(
        overlays > 0 && overlays < 40,
        "clipped viewport must only build visible link overlays, got {overlays} for 120 total links"
    );

    press(cx, "tab");
    assert_eq!(
        frame(cx).focused().expect("first visible link").name,
        "src/mod_00.rs:12"
    );

    host.update(cx, |host, cx| {
        host.scroll.set_offset(gpui::point(px(0.), px(-1400.)));
        cx.notify();
    });
    cx.run_until_parked();

    press(cx, "enter");
    assert_eq!(
        *opened.borrow(),
        ["/synthetic/src/mod_00.rs"],
        "a focused link scrolled off-screen must remain keyboard-activatable"
    );

    let visible_bottom = frame(cx)
        .measurements()
        .into_iter()
        .find(|node| {
            node.control.role == "Link"
                && node.control.name.starts_with("docs ")
                && node.bounds[1] >= 0.
                && node.bounds[1] < 160.
        })
        .expect("a scrolled-into-view web link");
    let [x, y, width, height] = visible_bottom.bounds;
    cx.simulate_click(
        gpui::point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(
        opened
            .borrow()
            .last()
            .is_some_and(|url| url.starts_with("https://example.invalid/p/")),
        "clicking a newly scrolled-into-view link must open it: {:?}",
        opened.borrow()
    );
}

#[gpui::test]
fn escaped_space_and_spaced_local_paths_resolve_to_file_references(cx: &mut TestAppContext) {
    let paths = Rc::new(RefCell::new(Vec::new()));
    let captured = paths.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Host(
            captured,
            focus,
            Menus::default(),
            "Watch /Users/synthetic/My\\ Videos/demo.mp4 and `/Users/synthetic/My Videos/clip.mov`.",
        )
    });
    cx.simulate_a11y_activation();
    for node in frame(cx)
        .measurements()
        .into_iter()
        .filter(|node| node.control.role == "Link")
    {
        let [x, y, width, height] = node.bounds;
        cx.simulate_click(
            gpui::point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
            gpui::Modifiers::none(),
        );
    }
    let opened: Vec<String> = paths.borrow().iter().map(|p| p.path.clone()).collect();
    assert_eq!(
        opened,
        [
            "/Users/synthetic/My Videos/demo.mp4",
            "/Users/synthetic/My Videos/clip.mov",
        ]
    );
}
