use super::*;
use minicode_ui::row_fill::row_fill;

impl SessionOverview {
    pub(super) fn render_changes(
        &self,
        cwd: &str,
        files: &[CheckpointFile],
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .children(files.iter().map(|file| {
                let group = SharedString::from(format!("overview-change-{}", file.relative));
                let hover = theme.fill_subtle;
                let strong = theme.text;
                let name = file
                    .relative
                    .rsplit('/')
                    .next()
                    .unwrap_or(&file.relative)
                    .to_owned();
                let diff = (cwd.to_owned(), file.path.clone());
                let tools = window
                    .use_keyed_state(SharedString::from(format!("{group}-tools")), cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone();
                let revealed = tools.contains_focused(window, cx);
                let open = (file.status != GitFileStatus::Deleted).then(|| file.path.clone());
                div()
                    .group(group.clone())
                    .flex()
                    .h(px(CHANGE_ROW))
                    .min_w_0()
                    .items_center()
                    .rounded(RADIUS_DESKTOP.sm)
                    .relative()
                    .child(
                        row_fill()
                            .rounded(RADIUS_DESKTOP.sm)
                            .group_hover(group.clone(), move |style| style.bg(hover)),
                    )
                    .child(
                        div()
                            .id(group.clone())
                            .debug_selector({
                                let group = group.clone();
                                move || group.to_string()
                            })
                            .tooltip(tooltip(file.relative.clone()))
                            .named(gpui::Role::Button, file.relative.clone())
                            .reachable(minicode_ui::focus::minicode_outline(theme))
                            .flex()
                            .h_full()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap(px(8.))
                            .rounded(RADIUS_DESKTOP.sm)
                            .px(px(8.))
                            .text_color(theme.text_tertiary)
                            .hover(move |style| style.text_color(strong))
                            .cursor_pointer()
                            .on_click(cx.listener(move |overview, _: &ClickEvent, _, cx| {
                                let (cwd, path) = diff.clone();
                                overview.emit(
                                    SessionEvent::OpenSessionChanges {
                                        cwd,
                                        path: Some(path),
                                    },
                                    cx,
                                )
                            }))
                            .child(file_type_icon(&name, px(CHANGE_ICON)))
                            .child(change_path(&file.relative, theme, cx))
                            .child(diff_counts(file, theme)),
                    )
                    .children(open.map(|path| {
                        div()
                            .track_focus(&tools)
                            .flex()
                            .flex_none()
                            .pr(px(2.))
                            .opacity(if revealed { 1. } else { 0. })
                            .group_hover(group.clone(), |style| style.opacity(1.))
                            .child(
                                tool(
                                    format!("{group}-open"),
                                    HugeIcon::File,
                                    format!("Open {name}"),
                                )
                                .on_click(cx.listener(
                                    move |overview, _, _, cx| {
                                        overview.emit(
                                            SessionEvent::OpenFile(CodePath {
                                                path: path.clone(),
                                                line: None,
                                            }),
                                            cx,
                                        )
                                    },
                                )),
                            )
                    }))
            }))
    }
}
