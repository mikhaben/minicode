use super::*;
use minicode_connection::minicode_protocol::sessions::{PreviewLineKind, ToolPreview};
use minicode_display::paths::display_path;
use minicode_display::tool_title::is_edit_tool;
use minicode_ui::file_icon::file_type_icon;
use minicode_ui::type_scale::{PX_10, PX_11};

const MAX_LINES: usize = 6;

pub fn approval_preview(
    request: &str,
    block: &Block,
    cwd: &str,
    theme: &Theme,
    mono: &SharedString,
) -> Option<AnyElement> {
    let Block::Tool(tool) = block else {
        return None;
    };
    let preview = tool.preview.as_ref()?;
    if !is_edit_tool(tool.kind.as_deref(), Some(&tool.title), Some(preview.kind)) {
        return None;
    }
    Some(write_preview(request, preview, cwd, theme, mono, MAX_LINES))
}

pub(crate) fn write_preview(
    request: &str,
    preview: &ToolPreview,
    cwd: &str,
    theme: &Theme,
    mono: &SharedString,
    max_lines: usize,
) -> AnyElement {
    let label = preview
        .path
        .as_deref()
        .map(|path| display_path(path, Some(cwd)))
        .or(preview.file_name.as_deref())
        .or(preview.title.as_deref())
        .unwrap_or("File");
    let file = preview.file_name.as_deref().unwrap_or(label);
    let lines = preview.lines.as_deref().unwrap_or_default();
    let diff = preview.content_only
        || lines
            .iter()
            .any(|line| line.kind != PreviewLineKind::Context);
    let selector = format!("approval-preview-{request}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .named(Role::Group, format!("Proposed edit: {label}"))
        .overflow_hidden()
        .rounded(RADIUS_DESKTOP.md)
        .border_1()
        .border_color(theme.stroke_control)
        .bg(theme.fill_hover)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(8.))
                .child(file_type_icon(file, px(16.)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .font_family(mono.clone())
                        .text_step(PX_12)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(label.to_owned()),
                )
                .children(minicode_source_control::diff_view::diff_counts(
                    u64::from(preview.additions.unwrap_or(0)),
                    u64::from(preview.deletions.unwrap_or(0)),
                    theme,
                )),
        )
        .when(diff, |view| {
            view.child(div().h(px(1.)).bg(theme.fill_control))
                .when(preview.content_only && lines.is_empty(), |view| {
                    view.child(
                        div()
                            .px(px(12.))
                            .py(px(8.))
                            .font_family(mono.clone())
                            .text_step(PX_12)
                            .text_color(theme.text_tertiary)
                            .child("Empty file"),
                    )
                })
                .children(
                    lines
                        .iter()
                        .take(max_lines)
                        .enumerate()
                        .map(|(index, line)| {
                            let (fill, ink, mark) = match line.kind {
                                PreviewLineKind::Add => (theme.diff_add, theme.done, "+"),
                                PreviewLineKind::Del => (theme.diff_del, theme.failed, "\u{2212}"),
                                PreviewLineKind::Context => {
                                    (gpui::transparent_black(), theme.text_faint, " ")
                                }
                            };
                            let selector = format!("approval-preview-{request}-line-{index}");
                            div()
                                .debug_selector(move || selector.clone())
                                .relative()
                                .flex()
                                .items_baseline()
                                .bg(fill)
                                .font_family(mono.clone())
                                .when(line.kind != PreviewLineKind::Context, |row| {
                                    row.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .top_0()
                                            .bottom_0()
                                            .w(px(2.))
                                            .bg(ink),
                                    )
                                })
                                .child(
                                    div()
                                        .w(px(28.))
                                        .flex_shrink_0()
                                        .pr(px(4.))
                                        .text_right()
                                        .text_step(PX_10)
                                        .text_color(theme.text_faint)
                                        .child(
                                            line.number
                                                .map(|number| number.to_string())
                                                .unwrap_or_default(),
                                        ),
                                )
                                .child(
                                    div()
                                        .w(px(12.))
                                        .flex_shrink_0()
                                        .text_center()
                                        .text_step(PX_10)
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(ink)
                                        .child(mark),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .pr(px(8.))
                                        .truncate()
                                        .text_step(PX_11)
                                        .line_height(px(18.))
                                        .text_color(theme.text)
                                        .child(line.text.clone()),
                                )
                        }),
                )
        })
        .into_any_element()
}
