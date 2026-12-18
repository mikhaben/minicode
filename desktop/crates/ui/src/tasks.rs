use crate::text_selection::{self, Fragments, Selection};
use crate::type_scale::{TextStep, TypeScaled};
use gpui::{
    AnyElement, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Styled,
    StyledText, div, relative,
};
use minicode_protocol::sessions::{TaskStatus, TasksBlock};

#[derive(Clone, Debug)]
pub struct TasksLook {
    pub text_size: TextStep,
    pub line_height: f32,
    pub ink: Hsla,
    pub meta_size: TextStep,
    pub meta_ink: Hsla,
    pub list_top: Pixels,
    pub indent: Pixels,
    pub item_gap: Pixels,
    pub status_word: fn(TaskStatus) -> &'static str,
}

pub fn tasks(look: &TasksLook, tasks: &TasksBlock) -> AnyElement {
    render(look, tasks, None)
}

pub fn selectable_tasks(
    look: &TasksLook,
    tasks: &TasksBlock,
    selection: &Selection,
    scope: SharedString,
) -> AnyElement {
    render(look, tasks, Some((selection, scope)))
}

fn render(
    look: &TasksLook,
    tasks: &TasksBlock,
    selection: Option<(&Selection, SharedString)>,
) -> AnyElement {
    let fragments = selection
        .as_ref()
        .map(|(selection, scope)| Fragments::new(selection, scope.clone()));
    let text = |text: String| {
        let text: SharedString = text.into();
        let styled = StyledText::new(text.clone());
        let layout = styled.layout().clone();
        text_selection::wrap(fragments.as_ref(), text, layout, styled.into_any_element())
    };
    let meta = |value: String| {
        div()
            .text_step(look.meta_size)
            .text_color(look.meta_ink)
            .child(text(value))
    };
    let root = div()
        .text_step(look.text_size)
        .line_height(relative(look.line_height))
        .text_color(look.ink)
        .child(text(tasks.text.clone()))
        .children(tasks.explanation.clone().map(meta))
        .child(
            div()
                .mt(look.list_top)
                .pl(look.indent)
                .flex()
                .flex_col()
                .gap(look.item_gap)
                .children(tasks.items.iter().enumerate().map(|(index, item)| {
                    let selector = format!("task-{}-{index}-status", tasks.id);
                    div().flex().child(text(format!("• {}", item.text))).child(
                        meta(format!(" · {}", (look.status_word)(item.status)))
                            .debug_selector(move || selector.clone()),
                    )
                })),
        );
    match selection {
        Some((selection, scope)) => {
            let selector = scope.to_string();
            selection
                .root(
                    root.id(scope.clone())
                        .debug_selector(move || selector.clone()),
                    scope,
                )
                .into_any_element()
        }
        None => root.into_any_element(),
    }
}
