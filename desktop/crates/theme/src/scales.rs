use std::time::Duration;

use gpui::{BoxShadow, Hsla, Pixels, Point, Rgba, px};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radii {
    pub xs: Pixels,
    pub sm: Pixels,
    pub md: Pixels,
    pub lg: Pixels,
    pub xl: Pixels,
    pub pill: Pixels,
}

pub const RADIUS_DESKTOP: Radii = Radii {
    xs: px(4.),
    sm: px(6.),
    md: px(10.),
    lg: px(12.),
    xl: px(16.),
    pill: px(999.),
};

pub(crate) const fn black(alpha: f32) -> Hsla {
    Hsla {
        h: 0.,
        s: 0.,
        l: 0.,
        a: alpha,
    }
}

pub(crate) const fn css_box_shadow(
    offset_y: f32,
    css_blur: f32,
    spread: f32,
    color: Hsla,
) -> BoxShadow {
    BoxShadow {
        color,
        offset: Point {
            x: px(0.),
            y: px(offset_y),
        },
        blur_radius: px(css_blur / 2.),
        spread_radius: px(spread),
        inset: false,
    }
}

const fn opaque(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.,
        g: ((hex >> 8) & 0xff) as f32 / 255.,
        b: (hex & 0xff) as f32 / 255.,
        a: 1.,
    }
}

pub const QR_PAPER: Rgba = opaque(0xf4f5f8);
pub const QR_INK: Rgba = opaque(0x141826);
pub const QR_EXPIRED_INK: Rgba = opaque(0x1b1f2c);
pub const GLINT_MIX_TARGET: Rgba = opaque(0xffffff);

pub const SHADOW_FLOAT: BoxShadow = css_box_shadow(3., 8., 0., black(0.22));
pub const SHADOW_PANEL: BoxShadow = css_box_shadow(12., 28., -6., black(0.45));
pub const SHADOW_DIALOG: BoxShadow = css_box_shadow(24., 60., -12., black(0.6));

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub ease: [f32; 4],
    pub quick: Duration,
    pub base: Duration,
    pub slow: Duration,
}

pub const MOTION: Motion = Motion {
    ease: [0.22, 1., 0.36, 1.],
    quick: Duration::from_millis(160),
    base: Duration::from_millis(220),
    slow: Duration::from_millis(380),
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opacity {
    pub disabled: f32,
    pub pressed: f32,
}

pub const OPACITY: Opacity = Opacity {
    disabled: 0.4,
    pressed: 0.7,
};
