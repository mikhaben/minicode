use gpui::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox_start::InboxCard;
use minicode_connection::minicode_protocol::inbox::InboxKind;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::forge_mark;
use minicode_ui::icon::{HugeIcon, Icon};

use crate::inbox::card::label_chip;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_13, TypeScaled};

pub fn mini_card(
    card: &InboxCard,
    theme: &Theme,
    on_dismiss: Option<impl Fn(&mut Window, &mut App) + 'static>,
) -> AnyElement {
    let provider = card.provider_label();
    let url = card.url.clone();
    let hover = theme.fill_control;
    let ink = theme.text;
    let open = div()
        .id("inbox-card-open")
        .named(gpui::Role::Button, SharedString::from(card.open_label()))
        .when(!url.is_empty(), |button| {
            button.tooltip(minicode_ui::tooltip::tooltip(match provider {
                Some(provider) => format!("Open in {provider}"),
                None => card.url.clone(),
            }))
        })
        .flex()
        .flex_col()
        .w_full()
        .when(!url.is_empty(), |button| {
            button
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .on_click(move |_, _, cx| cx.open_url(&url))
        })
        .child(match provider {
            Some(_) => div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .child(forge_mark(&card.provider, px(14.), theme.text_tertiary))
                .child(Icon::new(
                    if card.kind == InboxKind::Pr {
                        HugeIcon::GitPullRequest
                    } else {
                        HugeIcon::CircleDot
                    },
                    px(12.),
                    theme.text_tertiary,
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_step(PX_11)
                        .text_color(theme.text_tertiary)
                        .child(format!("{} · {}", card.kind_label(), card.identifier)),
                ),
            None => div()
                .truncate()
                .text_step(PX_11)
                .text_color(theme.text_tertiary)
                .child(card.url.clone()),
        })
        .child(
            div()
                .mt(px(4.))
                .line_clamp(1)
                .text_step(PX_13)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(card.title.clone()),
        )
        .when(provider.is_some(), |button| {
            button.child(
                div()
                    .mt(px(4.))
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_step(PX_11)
                            .text_color(theme.text_tertiary)
                            .child(card.source.clone()),
                    )
                    .when(!card.labels.is_empty(), |row| {
                        row.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(4.))
                                .children(
                                    card.labels
                                        .iter()
                                        .map(|label| label_chip(label, true, theme))
                                        .collect::<Vec<_>>(),
                                ),
                        )
                    }),
            )
        });
    let dismiss = on_dismiss.map(|dismiss| {
        div()
            .id("inbox-card-remove")
            .named(gpui::Role::Button, SharedString::from(card.remove_label()))
            .tooltip(minicode_ui::tooltip::tooltip("Remove"))
            .absolute()
            .right(px(6.))
            .top(px(6.))
            .flex()
            .size(px(20.))
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.xs)
            .cursor_pointer()
            .hover(move |button| button.bg(hover).text_color(ink))
            .reachable(minicode_outline(theme))
            .on_click(move |_, window, cx| dismiss(window, cx))
            .child(Icon::new(HugeIcon::X, px(12.), theme.text_faint))
    });
    div()
        .px(px(12.))
        .pt(px(8.))
        .child(
            div()
                .relative()
                .rounded(RADIUS_DESKTOP.sm)
                .border_1()
                .border_color(theme.stroke_control)
                .bg(theme.fill_hover)
                .px(px(10.))
                .py(px(8.))
                .pr(px(32.))
                .child(open)
                .children(dismiss),
        )
        .into_any_element()
}
