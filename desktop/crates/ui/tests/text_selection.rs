use gpui::prelude::FluentBuilder;
use std::rc::Rc;

use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement,
    Pixels, Point, Render, Styled, TestAppContext, VisualTestContext, Window, div, point, px,
};
use minicode_markdown::Document;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::field::FieldColors;
use minicode_ui::markdown::{Markdown, MarkdownLook};
use minicode_ui::text_selection::{self, Selection};

const FIRST: &str = "Hello café world.\n\n```rust\nlet x = 1;\n```\n\nTail line.";
const SECOND: &str = "Other reply.";

struct Host {
    across: bool,
    third: bool,
    selection: Selection,
    first: Document,
    second: Document,
    look: Rc<MarkdownLook>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let reply = |scope: &'static str, document: &Document| {
            div().debug_selector(move || scope.to_owned()).child(
                Markdown::new(scope, document.blocks().to_vec(), self.look.clone())
                    .selectable(self.selection.clone(), scope),
            )
        };
        let root = div()
            .id("selection-host")
            .w(px(480.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(reply("reply-1", &self.first))
            .child(reply("reply-2", &self.second))
            .when(self.third, |root| {
                root.child(reply("reply-3", &Document::new("A new reply.")))
            });
        if self.across {
            let mut scopes = vec!["reply-1".into(), "reply-2".into()];
            if self.third {
                scopes.push("reply-3".into());
            }
            self.selection.across_scopes(root, scopes)
        } else {
            root
        }
    }
}

fn mount(cx: &mut TestAppContext) -> (Selection, &mut VisualTestContext) {
    mount_mode(cx, false)
}

fn mount_mode(cx: &mut TestAppContext, across: bool) -> (Selection, &mut VisualTestContext) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(FieldColors::minicode(&theme));
        text_selection::bind_keys(cx);
    });
    let look = Rc::new(MarkdownLook::minicode(&theme, "Menlo"));
    let (host, cx) = cx.add_window_view(move |_, cx| Host {
        across,
        third: false,
        selection: Selection::new(cx),
        first: Document::new(FIRST),
        second: Document::new(SECOND),
        look,
    });
    cx.run_until_parked();
    let selection = host.read_with(cx, |host, _| host.selection.clone());
    (selection, cx)
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn line_start(cx: &mut VisualTestContext, selector: &'static str) -> Point<Pixels> {
    let block = bounds(cx, selector);
    point(block.left() + px(1.), block.top() + px(6.))
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn a_drag_from_a_paragraph_into_code_selects_both_and_copies_them(cx: &mut TestAppContext) {
    let (selection, cx) = mount(cx);
    let from = line_start(cx, "reply-1");
    let code = bounds(cx, "markdown-code-body");
    let to = point(code.right() - px(2.), code.center().y);
    drag(cx, from, to);
    assert_eq!(
        selection.text().as_deref(),
        Some("Hello café world.\nlet x = 1;")
    );
    assert!(
        selection.menu_anchor().is_some(),
        "a released selection offers its menu"
    );
    cx.simulate_keystrokes("cmd-c");
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("Hello café world.\nlet x = 1;".to_owned())
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(selection.text(), None, "Escape lets the selection go");
}

#[gpui::test]
fn a_drag_into_the_next_reply_stays_inside_the_reply_it_started_in(cx: &mut TestAppContext) {
    let (selection, cx) = mount(cx);
    let from = line_start(cx, "reply-1");
    let other = bounds(cx, "reply-2");
    drag(cx, from, other.center());
    let text = selection.text().expect("a selection");
    assert!(text.starts_with("Hello"), "{text}");
    assert!(text.ends_with("Tail line."), "{text}");
    assert!(!text.contains("Other reply"), "{text}");
}

#[gpui::test]
fn an_opted_in_root_selects_and_copies_neighbouring_replies_in_document_order(
    cx: &mut TestAppContext,
) {
    let (selection, cx) = mount_mode(cx, true);
    let from = line_start(cx, "reply-1");
    let other = bounds(cx, "reply-2");
    let to = point(other.right(), other.bottom() - px(1.));
    drag(cx, from, to);
    let expected = "Hello café world.\nlet x = 1;\nTail line.\nOther reply.";
    assert_eq!(selection.text().as_deref(), Some(expected));
    cx.simulate_keystrokes("cmd-c");
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
            .as_deref(),
        Some(expected)
    );
    drag(cx, to, from);
    assert_eq!(
        selection.text().as_deref(),
        Some(expected),
        "reverse drags copy in reading order too"
    );
    cx.update(|window, cx| {
        window
            .root::<Host>()
            .flatten()
            .expect("host")
            .update(cx, |host, cx| {
                host.third = true;
                cx.notify();
            })
    });
    cx.run_until_parked();
    assert_eq!(
        selection.text().as_deref(),
        Some(expected),
        "a new reply does not erase the reader's selection"
    );
}

#[gpui::test]
fn a_click_selects_nothing_and_a_double_click_takes_the_word(cx: &mut TestAppContext) {
    let (selection, cx) = mount(cx);
    let at = line_start(cx, "reply-1");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(selection.text(), None);
    assert!(selection.menu_anchor().is_none());
    cx.simulate_click(at, Modifiers::none());
    cx.simulate_event(gpui::MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(selection.text().as_deref(), Some("Hello"));
}
