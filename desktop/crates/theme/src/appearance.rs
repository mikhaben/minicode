#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn hex(value: u32) -> Rgb {
        Rgb {
            r: (value >> 16) as u8,
            g: (value >> 8) as u8,
            b: value as u8,
        }
    }

    pub fn parse(text: &str) -> Option<Rgb> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(digits, 16).ok().map(Rgb::hex)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appearance {
    pub hue: u16,
    pub saturation: u8,
    pub lightness: u8,
    pub accent: Option<Rgb>,
}

impl Appearance {
    pub fn clamped(self) -> Appearance {
        Appearance {
            hue: self.hue.min(APPEARANCE_RANGES.hue.1),
            saturation: self.saturation.min(APPEARANCE_RANGES.saturation.1),
            lightness: self.lightness.min(APPEARANCE_RANGES.lightness.1),
            accent: self.accent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppearanceRanges {
    pub hue: (u16, u16),
    pub saturation: (u8, u8),
    pub lightness: (u8, u8),
}

pub const APPEARANCE_RANGES: AppearanceRanges = AppearanceRanges {
    hue: (0, 360),
    saturation: (0, 100),
    lightness: (0, 30),
};

pub const DEFAULT_APPEARANCE: Appearance = Appearance {
    hue: 240,
    saturation: 0,
    lightness: 9,
    accent: None,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccentPreset {
    pub id: &'static str,
    pub color: Option<Rgb>,
}

pub const ACCENT_PRESETS: [AccentPreset; 7] = [
    AccentPreset {
        id: "default",
        color: None,
    },
    AccentPreset {
        id: "blue",
        color: Some(Rgb::hex(0x4da3f5)),
    },
    AccentPreset {
        id: "violet",
        color: Some(Rgb::hex(0x8b5cf6)),
    },
    AccentPreset {
        id: "pink",
        color: Some(Rgb::hex(0xec4899)),
    },
    AccentPreset {
        id: "red",
        color: Some(Rgb::hex(0xef4444)),
    },
    AccentPreset {
        id: "amber",
        color: Some(Rgb::hex(0xf59e0b)),
    },
    AccentPreset {
        id: "green",
        color: Some(Rgb::hex(0x10b981)),
    },
];

const WCAG_DARK_INK_ABOVE: f64 = 0.179;

pub fn accent_foreground(color: Rgb) -> Rgb {
    let linear = |byte: u8| {
        let value = f64::from(byte) / 255.;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b);
    if luminance > WCAG_DARK_INK_ABOVE {
        Rgb::hex(0x000000)
    } else {
        Rgb::hex(0xffffff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_takes_only_six_digit_hex() {
        assert_eq!(Rgb::parse("#7C3AED"), Some(Rgb::hex(0x7c3aed)));
        assert_eq!(Rgb::parse("#fff"), None);
        assert_eq!(Rgb::parse("7c3aed"), None);
        assert_eq!(Rgb::parse("#7c3aeg"), None);
        assert_eq!(Rgb::parse("#+c3aed"), None);
    }

    #[test]
    fn clamped_holds_every_knob_in_its_range() {
        let wild = Appearance {
            hue: 999,
            saturation: 255,
            lightness: 99,
            accent: None,
        };
        assert_eq!(
            wild.clamped(),
            Appearance {
                hue: 360,
                saturation: 100,
                lightness: 30,
                accent: None
            }
        );
    }
}
