use std::rc::Rc;

use gpui::{App, ElementId, Hsla, MouseButton, Role, SharedString, Window, div, prelude::*, px};
use minicode_app_client::rules::appearance::{HexColor, PROJECT_COLOR_COUNT, Paint};
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::paint_color;
use minicode_ui::tooltip::tooltip;

const BUTTON: f32 = 20.;
const DOT: f32 = 14.;
const RING: f32 = 2.;
const ROW_GAP: f32 = 4.;
const ROW_PAD_X: f32 = 2.;
const PAD: f32 = 4.;
const CUSTOM_COLOR: &str = "Custom color";

pub fn selected_swatch(color_index: Option<u32>, custom: Option<&HexColor>) -> Option<usize> {
    if custom.is_some() {
        return None;
    }
    Some(color_index.map_or(0, |index| index as usize))
}

fn swatch(
    id: ElementId,
    label: SharedString,
    fill: Hsla,
    selected: bool,
    theme: &Theme,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .named(Role::Button, label.clone())
        .aria_toggled(if selected {
            gpui::accesskit::Toggled::True
        } else {
            gpui::accesskit::Toggled::False
        })
        .tooltip(tooltip(label))
        .reachable(minicode_outline(theme))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(BUTTON))
        .rounded_full()
        .when(selected, |button| {
            button.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .border(px(RING))
                    .border_color(theme.accent),
            )
        })
        .child(div().size(px(DOT)).rounded_full().bg(fill))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, window, cx| on_click(window, cx))
}

pub fn color_swatches(
    color_index: Option<u32>,
    custom: Option<HexColor>,
    theme: &Theme,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_custom: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui::Div {
    let selected = selected_swatch(color_index, custom.as_ref());
    let on_pick = Rc::new(on_pick);
    let palette = (0..PROJECT_COLOR_COUNT).map(|index| {
        let on_pick = on_pick.clone();
        swatch(
            ElementId::Name(format!("swatch-{index}").into()),
            format!("Color {}", index + 1).into(),
            paint_color(&Paint::Palette(index)),
            selected == Some(index),
            theme,
            move |window, cx| on_pick(index, window, cx),
        )
    });
    let custom_swatch = match &custom {
        Some(hex) => swatch(
            "swatch-custom".into(),
            CUSTOM_COLOR.into(),
            paint_color(&Paint::Custom(hex.clone())),
            true,
            theme,
            on_custom,
        ),
        None => swatch(
            "swatch-custom".into(),
            CUSTOM_COLOR.into(),
            gpui::transparent_black(),
            false,
            theme,
            on_custom,
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(DOT))
                        .rounded_full()
                        .overflow_hidden()
                        .child(minicode_ui::controls::hue_wheel()),
                ),
        ),
    };
    div().p(px(PAD)).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(ROW_GAP))
            .px(px(ROW_PAD_X))
            .children(palette)
            .child(
                custom_swatch
                    .debug_selector(|| "swatch-custom".into())
                    .children(minicode_ui::locator::locator(
                        cx,
                        minicode_ui::locator::Target::Press,
                        Some("swatch-custom".into()),
                        "Custom color".into(),
                    )),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_neutral_swatch_stands_for_no_colour() {
        assert_eq!(selected_swatch(None, None), Some(0));
        assert_eq!(selected_swatch(Some(4), None), Some(4));
    }
}
