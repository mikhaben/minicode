use super::*;

pub(super) fn mute(project: &RailProject, theme: &Theme) -> Option<AnyElement> {
    let status = project.mute_status.as_ref()?;
    let selector = format!("rail-project-muted-{}", project.path);
    Some(
        div()
            .id(ElementId::Name(selector.clone().into()))
            .debug_selector(move || selector)
            .named(Role::Image, status.clone())
            .tooltip(tooltip(status.clone()))
            .flex_none()
            .size(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::new(HugeIcon::BellOff, px(14.), theme.needs))
            .into_any_element(),
    )
}
