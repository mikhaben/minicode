use gpui::{Hsla, Rgba};

use crate::appearance::Rgb;
use crate::tokens::Theme;

pub const TERMINAL_ANSI: [Rgb; 16] = [
    Rgb::hex(0x1d2428),
    Rgb::hex(0xf87171),
    Rgb::hex(0x4ade80),
    Rgb::hex(0xfbbf24),
    Rgb::hex(0x60a5fa),
    Rgb::hex(0xc084fc),
    Rgb::hex(0x22d3ee),
    Rgb::hex(0xe8eef2),
    Rgb::hex(0x64748b),
    Rgb::hex(0xfca5a5),
    Rgb::hex(0x86efac),
    Rgb::hex(0xfde68a),
    Rgb::hex(0x93c5fd),
    Rgb::hex(0xd8b4fe),
    Rgb::hex(0x67e8f9),
    Rgb::hex(0xf8fafc),
];

const SELECTION_ALPHA: f32 = 0.18;
const SELECTION_INACTIVE_ALPHA: f32 = 0.08;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalColors {
    pub foreground: Hsla,
    pub cursor: Hsla,
    pub cursor_accent: Hsla,
    pub selection: Hsla,
    pub selection_inactive: Hsla,
    pub query_foreground: Rgb,
    pub query_background: Rgb,
    pub query_cursor: Rgb,
}

pub fn terminal_rgb(color: Rgb) -> Hsla {
    Rgba {
        r: f32::from(color.r) / 255.,
        g: f32::from(color.g) / 255.,
        b: f32::from(color.b) / 255.,
        a: 1.,
    }
    .into()
}

pub fn terminal_indexed(index: u8) -> Rgb {
    match index {
        0..=15 => TERMINAL_ANSI[usize::from(index)],
        16..=231 => {
            let cube = index - 16;
            let level = |step: u8| if step == 0 { 0 } else { 55 + step * 40 };
            Rgb {
                r: level(cube / 36),
                g: level((cube / 6) % 6),
                b: level(cube % 6),
            }
        }
        _ => {
            let gray = 8 + (index - 232) * 10;
            Rgb {
                r: gray,
                g: gray,
                b: gray,
            }
        }
    }
}

fn opaque(color: Hsla) -> Rgb {
    let rgba = color.to_rgb();
    let byte = |channel: f32| (channel.clamp(0., 1.) * 255.).round() as u8;
    Rgb {
        r: byte(rgba.r),
        g: byte(rgba.g),
        b: byte(rgba.b),
    }
}

impl Theme {
    pub fn terminal(&self) -> TerminalColors {
        let white = terminal_rgb(Rgb::hex(0xffffff));
        TerminalColors {
            foreground: self.text,
            cursor: self.accent,
            cursor_accent: terminal_rgb(Rgb::hex(0x000000)),
            selection: white.alpha(SELECTION_ALPHA),
            selection_inactive: white.alpha(SELECTION_INACTIVE_ALPHA),
            query_foreground: opaque(self.text),
            query_background: opaque(self.bg),
            query_cursor: opaque(self.accent),
        }
    }
}
