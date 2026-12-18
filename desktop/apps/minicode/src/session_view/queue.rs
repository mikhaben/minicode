use super::*;
use minicode_ui::type_scale::TypeScaled;

fn queue_button(
    id: SharedString,
    label: &'static str,
    hover: Hsla,
    hover_text: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(ACTION_HEIGHT))
        .px(px(ACTION_INSET))
        .rounded(RADIUS_DESKTOP.sm)
        .hover(move |style| style.bg(hover).text_color(hover_text))
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
}

impl SessionView {
    pub(super) fn render_queue(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let theme = *theme(cx);
        let composer_empty = self.composer.read(cx).is_empty(cx);
        let rows = self
            .outgoing
            .iter()
            .filter(|item| !matches!(item.delivery, Delivery::Sending))
            .map(|item| {
                let local = item.local;
                let retrying = matches!(item.delivery, Delivery::Retrying { .. });
                div()
                    .flex()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .min_h(px(ROW_HEIGHT))
                    .text_step(ROW_TEXT)
                    .child(Icon::new(
                        HugeIcon::ListEnd,
                        px(ROW_ICON),
                        theme.text_tertiary,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_secondary)
                            .child(SharedString::from(item.text.clone())),
                    )
                    .child(div().flex_1())
                    .child(div().flex_none().text_step(SMALL_TEXT).child(UNCERTAIN))
                    .when(!retrying, |row| {
                        row.child(queue_button(
                            SharedString::from(format!("discard-{local}")),
                            discard_label(composer_empty),
                            theme.fill_control,
                            theme.text,
                            cx.listener(move |view, _: &ClickEvent, _, cx| view.discard(local, cx)),
                        ))
                    })
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return None;
        }
        Some(
            div()
                .rounded_t(RADIUS_DESKTOP.md)
                .border_1()
                .border_b_0()
                .border_color(theme.stroke_control)
                .bg(theme.fill_subtle)
                .px(px(CARD_INSET))
                .text_color(theme.text_tertiary)
                .children(rows),
        )
    }
}
