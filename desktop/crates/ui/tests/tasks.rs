use std::rc::Rc;

use gpui::{
    Context, InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement, Render,
    Styled, TestAppContext, Window, div, point, px,
};
use minicode_markdown::Document;
use minicode_protocol::sessions::{TaskStatus, TasksBlock};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::tasks::{TasksLook, selectable_tasks, tasks};
use minicode_ui::text_selection::Selection;
use minicode_ui::type_scale::{PX_12, PX_15};
use minicode_ui::{Markdown, MarkdownLook};

struct Host {
    selection: Selection,
    selectable: bool,
    tasks: TasksBlock,
    look: TasksLook,
    markdown: Rc<MarkdownLook>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let checklist = if self.selectable {
            selectable_tasks(&self.look, &self.tasks, &self.selection, "checklist".into())
        } else {
            tasks(&self.look, &self.tasks)
        };
        let root = div()
            .id("task-host")
            .w(px(480.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(
                div()
                    .debug_selector(|| "checklist-container".into())
                    .child(checklist),
            )
            .child(
                div().debug_selector(|| "next-reply".into()).child(
                    Markdown::new(
                        "reply",
                        Document::new("Next reply.").blocks().to_vec(),
                        self.markdown.clone(),
                    )
                    .selectable(self.selection.clone(), "reply"),
                ),
            );
        self.selection
            .across_scopes(root, vec!["checklist".into(), "reply".into()])
    }
}

fn mount(cx: &mut TestAppContext, selectable: bool) -> &mut gpui::VisualTestContext {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        minicode_ui::text_selection::bind_keys(cx);
    });
    let (_, cx) = cx.add_window_view(|_, cx| Host {
        selection: Selection::new(cx), selectable,
        tasks: serde_json::from_value(serde_json::json!({"id":"plan","text":"Plan","explanation":"A small plan","items":[{"text":"Build","status":"pending"}]})).expect("checklist"),
        look: TasksLook { text_size:PX_15, line_height:1.6, ink:theme.text, meta_size:PX_12, meta_ink:theme.text_secondary, list_top:px(8.), indent:px(16.), item_gap:px(2.), status_word: |status| if status == TaskStatus::Pending { "Pending" } else { "Unknown" } },
        markdown: Rc::new(MarkdownLook::minicode(&theme, "Menlo")),
    });
    cx.run_until_parked();
    cx
}

#[gpui::test]
fn an_opted_in_checklist_copies_its_title_items_and_status_with_the_next_reply(
    cx: &mut TestAppContext,
) {
    let cx = mount(cx, true);
    let first = cx.debug_bounds("checklist-container").expect("tasks");
    let last = cx.debug_bounds("next-reply").expect("reply");
    cx.simulate_mouse_down(
        point(first.left() + px(1.), first.top() + px(6.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    let end = point(last.right(), last.bottom() - px(1.));
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-c");
    let copied = cx
        .update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("copied text");
    assert!(copied.starts_with("Plan\nA small plan"), "{copied}");
    assert!(
        copied.contains("Build") && copied.contains("Pending"),
        "{copied}"
    );
    assert!(copied.ends_with("Next reply."), "{copied}");
}

#[gpui::test]
fn the_default_checklist_still_draws_status_without_joining_reply_selection(
    cx: &mut TestAppContext,
) {
    let cx = mount(cx, false);
    assert!(cx.debug_bounds("task-plan-0-status").is_some());
    let first = cx.debug_bounds("checklist-container").expect("tasks");
    let last = cx.debug_bounds("next-reply").expect("reply");
    cx.simulate_mouse_down(
        point(last.left() + px(65.), last.top() + px(6.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    let end = point(first.left(), first.top());
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-c");
    let copied = cx
        .update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("reply selection");
    assert!("Next reply.".starts_with(&copied), "{copied}");
    assert!(!copied.contains("Plan"), "{copied}");
}
