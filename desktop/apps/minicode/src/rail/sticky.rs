use super::*;

pub fn render_item(
    workspace: &Workspace,
    item: &RailItem,
    state: RowState,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    render_item_mode(workspace, item, state, false, theme, window, cx)
}

pub fn render_sticky_item(
    workspace: &Workspace,
    item: &RailItem,
    dimmed: bool,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    render_item_mode(
        workspace,
        item,
        RowState {
            active: None,
            picked: &HashSet::new(),
            renaming: None,
            drag: RowDrag::default(),
            linked_update: false,
            dimmed,
        },
        true,
        theme,
        window,
        cx,
    )
}
