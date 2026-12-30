use gpui::{
    AnyElement, InteractiveElement, IntoElement, Role, SharedString, StatefulInteractiveElement,
    Styled, div, px,
};
use minicode_connection::minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};
use minicode_theme::Theme;

use minicode_ui::a11y::Named;

pub fn short_kind(kind: WorkItemKind) -> &'static str {
    if kind == WorkItemKind::Pr {
        "PR"
    } else {
        "issue"
    }
}

pub fn linked_update_tooltip(linked: &LinkedWorkItem) -> String {
    format!(
        "Linked {} updated since this session",
        short_kind(linked.kind)
    )
}

pub fn linked_update_dot(session_id: &str, linked: &LinkedWorkItem, theme: &Theme) -> AnyElement {
    div()
        .id(SharedString::from(format!("linked-update-{session_id}")))
        .debug_selector({
            let selector = format!("linked-update-{session_id}");
            move || selector
        })
        .named(Role::Image, "Linked work item updated")
        .tooltip(minicode_ui::tooltip::tooltip(linked_update_tooltip(linked)))
        .flex_none()
        .size(px(6.))
        .rounded_full()
        .bg(theme.text)
        .into_any_element()
}
