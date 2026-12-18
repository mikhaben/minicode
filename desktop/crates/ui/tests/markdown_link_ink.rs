use std::{cell::RefCell, rc::Rc};

use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    div, point, prelude::FluentBuilder, px,
};
use minicode_markdown::Document;
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::{
    a11y::Tree,
    markdown::{Markdown, MarkdownLook},
};

struct Host(Rc<MarkdownLook>);

type OpenedPaths = Rc<RefCell<Vec<minicode_ui::code_block::CodePath>>>;
struct HandlerHost(Option<OpenedPaths>);

impl Render for HandlerHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Markdown::new(
            "web-only",
            Document::new("/Users/me/x/report.md https://example.invalid/docs")
                .blocks()
                .to_vec(),
            Rc::new(look()),
        )
        .when(self.0.is_none(), |markdown| {
            markdown.on_link(|target, _, cx| cx.open_url(target))
        })
        .when_some(self.0.clone(), |markdown, paths| {
            markdown.on_inline_code_path(move |path, _, _| paths.borrow_mut().push(path.clone()))
        })
    }
}

#[gpui::test]
fn markdown_without_a_path_handler_leaves_paths_plain_but_still_links_urls(
    cx: &mut TestAppContext,
) {
    let (_, cx) = cx.add_window_view(|_, _| HandlerHost(None));
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    let names: Vec<_> = cx
        .update(|window, _| Tree::read(window))
        .expect("web-only markdown")
        .controls()
        .into_iter()
        .filter(|control| control.role == "Link")
        .map(|control| control.name)
        .collect();
    assert_eq!(names, ["https://example.invalid/docs"]);
}

#[gpui::test]
fn markdown_inline_path_handler_can_open_a_prose_path(cx: &mut TestAppContext) {
    let paths = OpenedPaths::default();
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        HandlerHost(Some(paths.clone()))
    });
    hover("/Users/me/x/report.md", cx);
    let at = cx.update(|window, _| window.mouse_position());
    cx.simulate_click(at, gpui::Modifiers::none());
    assert_eq!(
        paths.borrow().first().map(|path| path.path.as_str()),
        Some("/Users/me/x/report.md")
    );
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(480.)).font_family("Inter").child(
            Markdown::new(
                "link-ink",
                Document::new(
                    "`file.rs`\n\n`code`\n\n[Docs](https://example.invalid/docs)\n\nprose",
                )
                .blocks()
                .to_vec(),
                self.0.clone(),
            )
            .link_root(Some("/synthetic"), None)
            .on_code_path(|_, _, _| {}),
        )
    }
}

fn look() -> MarkdownLook {
    MarkdownLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), "Menlo")
}

fn hover(name: &str, cx: &mut VisualTestContext) {
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    let tree = cx
        .update(|window, _| Tree::read(window))
        .expect("markdown links");
    let node = tree
        .measurements()
        .into_iter()
        .find(|node| node.control.role == "Link" && node.control.name == name)
        .expect("link bounds");
    let [x, y, width, height] = node.bounds;
    cx.simulate_mouse_move(
        point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
        None,
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
}

#[gpui::test]
fn markdown_hover_underlines_file_chips_and_prose_links_in_link_ink(cx: &mut TestAppContext) {
    let look = Rc::new(look());
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        Host(look.clone())
    });
    cx.run_until_parked();
    assert!(
        cx.update(|window, _| window.painted_underlines())
            .is_empty()
    );
    for name in ["file.rs", "Docs"] {
        hover(name, cx);
        let lines = cx.update(|window, _| window.painted_underlines());
        assert_eq!(lines.len(), 1, "hovered {name} must have one underline");
        assert_eq!(lines[0].color, look.link);
        cx.simulate_mouse_move(point(px(900.), px(900.)), None, gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.update(|window, _| window.painted_underlines())
                .is_empty(),
            "hover underline must disappear after leaving {name}"
        );
    }
}

#[gpui::test]
fn markdown_minibot_links_stay_underlined_without_duplicate_hover_lines(cx: &mut TestAppContext) {
    let look = Rc::new(MarkdownLook::minibot(&minibot_tokens(MiniMode::Night)));
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        Host(look.clone())
    });
    cx.run_until_parked();
    let before = cx.update(|window, _| window.painted_underlines());
    assert_eq!(
        before.len(),
        2,
        "MiniBot underlines both kinds of link at rest"
    );
    assert!(before.iter().all(|line| line.color == look.link));
    for name in ["file.rs", "Docs"] {
        hover(name, cx);
        assert_eq!(
            cx.update(|window, _| window.painted_underlines()).len(),
            before.len()
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn markdown_painted_file_code_uses_link_ink_while_plain_code_and_prose_keep_body_ink() {
    use gpui::{PlatformTextSystem, TestDispatcher, frame_stats};
    use gpui_apple::AppleTextSystem;
    use std::{borrow::Cow, cell::RefCell, sync::Arc};

    let text = AppleTextSystem::new();
    text.add_fonts(vec![Cow::Borrowed(include_bytes!(
        "fixtures/inter-latin-opsz-normal.ttf"
    ))])
    .expect("Inter test font");
    let mut app =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(text));
    let seen = Rc::new(RefCell::new(Vec::new()));
    frame_stats::enable();
    frame_stats::observe_draws({
        let seen = seen.clone();
        move |scene, _, scale, _, _| {
            *seen.borrow_mut() = scene
                .monochrome_sprites
                .iter()
                .map(|sprite| (sprite.bounds.map(|v| px(v.0 / scale)), sprite.color))
                .chain(
                    scene
                        .subpixel_sprites
                        .iter()
                        .map(|sprite| (sprite.bounds.map(|v| px(v.0 / scale)), sprite.color)),
                )
                .collect::<Vec<_>>();
        }
    });
    let look = Rc::new(look());
    let (_, cx) = app.add_window_view(|_, _| Host(look.clone()));
    cx.run_until_parked();
    frame_stats::stop_observing_draws();
    for (selector, expected) in [
        ("markdown-block-0", look.link),
        ("markdown-block-1", look.ink),
        ("markdown-block-2", look.link),
        ("markdown-block-3", look.ink),
    ] {
        let bounds = cx.debug_bounds(selector).expect("markdown block");
        let colors: Vec<_> = seen
            .borrow()
            .iter()
            .filter(|(glyph, _)| bounds.contains(&glyph.center()))
            .map(|(_, color)| *color)
            .collect();
        assert!(!colors.is_empty(), "{selector} must paint real glyphs");
        assert!(
            colors.iter().all(|color| *color == expected),
            "{selector}: {colors:?} must use {expected:?}"
        );
    }
    let chips = cx.update(|window, _| {
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == gpui::Background::from(look.inline_code.fill))
            .count()
    });
    assert_eq!(chips, 2, "both linked and plain code keep their chips");
}
