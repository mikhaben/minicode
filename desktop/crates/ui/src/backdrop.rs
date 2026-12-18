use gpui::{Corners, Hsla, IntoElement, Pixels, Styled, backdrop_filter_marker, canvas, fill, px};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    pub blur: Pixels,
    pub saturation: f32,
}

impl Backdrop {
    pub const MINIBOT_GLASS: Backdrop = Backdrop {
        blur: px(22.),
        saturation: 1.6,
    };
    pub const MINICODE_FROST: Backdrop = Backdrop {
        blur: px(24.),
        saturation: 1.,
    };

    pub fn marker(self, scale_factor: f32) -> Hsla {
        backdrop_filter_marker(self.blur.as_f32() * scale_factor, self.saturation)
    }
}

pub fn backdrop(backdrop: Backdrop, tint: Hsla, radius: Pixels) -> impl IntoElement {
    debug_assert!(
        tint.a > 0.,
        "a backdrop needs a visible tint: GPUI drops a fully transparent fill, and the blur with it"
    );
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            window.paint_quad(
                fill(bounds, tint)
                    .corner_radii(Corners::all(radius).clamp_radii_for_quad_size(bounds.size))
                    .border_color(backdrop.marker(window.scale_factor())),
            );
        },
    )
    .absolute()
    .inset_0()
}
