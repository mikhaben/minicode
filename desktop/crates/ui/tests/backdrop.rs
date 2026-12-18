use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, black, div, px,
};
use minicode_ui::{Backdrop, backdrop};

struct Glass;

impl Render for Glass {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(div().relative().size(px(100.)).child(backdrop(
                Backdrop::MINIBOT_GLASS,
                black().opacity(0.4),
                px(12.),
            )))
    }
}

struct FloatingPill;

impl Render for FloatingPill {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(minicode_ui::glass_pill::glass_pill(
            "floating",
            false,
            div().child("Overview"),
            cx,
        ))
    }
}

struct PaddedGlass;

impl Render for PaddedGlass {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .relative()
                .size(px(100.))
                .p(px(16.))
                .child(backdrop(
                    Backdrop::MINIBOT_GLASS,
                    black().opacity(0.4),
                    px(12.),
                ))
                .child(div().h(px(20.))),
        )
    }
}

struct PillGlass;

const PILL_HEIGHT: f32 = 48.;

impl Render for PillGlass {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .relative()
                .w(px(200.))
                .h(px(PILL_HEIGHT))
                .rounded(px(999.))
                .child(backdrop(
                    Backdrop::MINIBOT_GLASS,
                    black().opacity(0.4),
                    px(999.),
                )),
        )
    }
}

mod ui {
    mod backdrop {
        use super::super::*;

        #[gpui::test]
        fn a_frosted_element_paints_a_quad_carrying_its_blur_and_saturation(
            cx: &mut TestAppContext,
        ) {
            let (_, cx) = cx.add_window_view(|_, _| Glass);
            cx.run_until_parked();
            let (filters, scale) = cx.update(|window, _| {
                (
                    window
                        .painted_quads()
                        .iter()
                        .filter_map(gpui::backdrop_filter)
                        .collect::<Vec<_>>(),
                    window.scale_factor(),
                )
            });
            assert_eq!(filters.len(), 1, "{filters:?}");
            assert!((filters[0].sigma - 22. * scale).abs() < 0.01, "{filters:?}");
            assert!((filters[0].saturation - 1.6).abs() < 0.01, "{filters:?}");
        }

        #[gpui::test]
        fn a_floating_pill_is_see_through_saturated_glass_not_the_dense_menu_frost(
            cx: &mut TestAppContext,
        ) {
            cx.update(|cx| {
                cx.set_global(minicode_theme::derive_theme(
                    &minicode_theme::DEFAULT_APPEARANCE,
                ))
            });
            let (_, cx) = cx.add_window_view(|_, _| FloatingPill);
            cx.run_until_parked();
            let (frosted, bg) = cx.update(|window, cx| {
                (
                    window
                        .painted_quads()
                        .iter()
                        .filter_map(|quad| Some((gpui::backdrop_filter(quad)?, quad.background)))
                        .collect::<Vec<_>>(),
                    minicode_ui::theme(cx).bg,
                )
            });
            assert_eq!(frosted.len(), 1, "{frosted:?}");
            let (filter, fill) = frosted[0];
            assert!((filter.saturation - 1.6).abs() < 0.01, "{filter:?}");
            assert_eq!(fill, minicode_ui::glass_pill::floating_tint(bg).into());
            const {
                assert!(
                    minicode_ui::glass_pill::FLOATING_TINT
                        < minicode_ui::popover::FROST_OPACITY_DEFAULT,
                    "a floating control shows more of what is behind it than a menu"
                );
            }
        }

        #[gpui::test]
        fn the_frost_fills_a_padded_parent_from_its_corner(cx: &mut TestAppContext) {
            let (_, cx) = cx.add_window_view(|_, _| PaddedGlass);
            cx.run_until_parked();
            let (frosted, expected) = cx.update(|window, _| {
                let frosted = window
                    .painted_quads()
                    .iter()
                    .filter(|quad| gpui::backdrop_filter(quad).is_some())
                    .map(|quad| quad.bounds)
                    .collect::<Vec<_>>();
                let parent =
                    gpui::Bounds::new(gpui::point(px(0.), px(0.)), gpui::size(px(100.), px(100.)));
                (frosted, vec![parent.scale(window.scale_factor())])
            });
            assert_eq!(frosted, expected);
        }

        #[gpui::test]
        fn a_pill_radius_is_clamped_to_half_its_height_so_the_frost_still_paints(
            cx: &mut TestAppContext,
        ) {
            let (_, cx) = cx.add_window_view(|_, _| PillGlass);
            cx.run_until_parked();
            let (radii, scale) = cx.update(|window, _| {
                (
                    window
                        .painted_quads()
                        .iter()
                        .filter(|quad| gpui::backdrop_filter(quad).is_some())
                        .map(|quad| quad.corner_radii)
                        .collect::<Vec<_>>(),
                    window.scale_factor(),
                )
            });
            let half = gpui::ScaledPixels::from(PILL_HEIGHT / 2. * scale);
            assert_eq!(radii.len(), 1, "{radii:?}");
            let corners = &radii[0];
            for corner in [
                corners.top_left,
                corners.top_right,
                corners.bottom_right,
                corners.bottom_left,
            ] {
                assert!(
                    corner <= half && corner > gpui::ScaledPixels::from(0.),
                    "{radii:?} against {half:?}"
                );
            }
        }
    }
}
