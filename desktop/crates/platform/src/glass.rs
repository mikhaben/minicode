use gpui::{Rgba, Window};

pub mod offscreen;

pub const BLUR_MIN: u8 = 1;
pub const BLUR_MAX: u8 = 64;
pub const BLUR_DEFAULT: u8 = 24;
pub const TINT_OPACITY_MIN: f64 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    pub tint: Rgba,
    pub opacity: f64,
    pub blur: u8,
}

pub fn enable(window: &mut Window, glass: Glass) {
    #[cfg(target_os = "macos")]
    crate::macos::enable_glass(window, glass);
    #[cfg(not(target_os = "macos"))]
    let _ = (window, glass);
}

pub fn disable(window: &mut Window, opaque: Rgba) {
    #[cfg(target_os = "macos")]
    crate::macos::disable_glass(window, opaque);
    #[cfg(not(target_os = "macos"))]
    let _ = (window, opaque);
}
