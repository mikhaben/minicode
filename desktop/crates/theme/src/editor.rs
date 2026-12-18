use gpui::Hsla;

use crate::appearance::Rgb;
use crate::terminal::terminal_rgb;
use crate::tokens::Theme;

pub const EDITOR_HEADING_TOKEN: &str = "var(--mc-heading)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorPalette {
    pub keyword: Rgb,
    pub callable: Rgb,
    pub string: Rgb,
    pub type_: Rgb,
    pub number: Rgb,
    pub comment: Rgb,
    pub property: Rgb,
    pub meta: Rgb,
    pub invalid: Rgb,
}

pub const EDITOR_PALETTE: EditorPalette = EditorPalette {
    keyword: Rgb::hex(0xff8ffd),
    callable: Rgb::hex(0xa5d5fe),
    string: Rgb::hex(0xb4fa72),
    type_: Rgb::hex(0xff8272),
    number: Rgb::hex(0xb4fa72),
    comment: Rgb::hex(0xfefdc2),
    property: Rgb::hex(0xd0d1fe),
    meta: Rgb::hex(0x8e8e8e),
    invalid: Rgb::hex(0xffc4bd),
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorSyntax {
    pub keyword: Hsla,
    pub heading: Hsla,
    pub callable: Hsla,
    pub string: Hsla,
    pub type_: Hsla,
    pub number: Hsla,
    pub comment: Hsla,
    pub property: Hsla,
    pub meta: Hsla,
    pub invalid: Hsla,
}

impl Theme {
    pub fn editor_syntax(&self) -> EditorSyntax {
        let palette = EDITOR_PALETTE;
        EditorSyntax {
            keyword: terminal_rgb(palette.keyword),
            heading: self.heading,
            callable: terminal_rgb(palette.callable),
            string: terminal_rgb(palette.string),
            type_: terminal_rgb(palette.type_),
            number: terminal_rgb(palette.number),
            comment: terminal_rgb(palette.comment),
            property: terminal_rgb(palette.property),
            meta: terminal_rgb(palette.meta),
            invalid: terminal_rgb(palette.invalid),
        }
    }
}
