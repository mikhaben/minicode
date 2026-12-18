use crate::appearance::Rgb;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GitGraphColors {
    pub lanes: [Rgb; 5],
    pub current: Rgb,
    pub upstream: Rgb,
}

pub const GIT_GRAPH_COLORS: GitGraphColors = GitGraphColors {
    lanes: [
        Rgb::hex(0xffb000),
        Rgb::hex(0xdc267f),
        Rgb::hex(0x994f00),
        Rgb::hex(0x40b0a6),
        Rgb::hex(0xb66dff),
    ],
    current: Rgb::hex(0x75beff),
    upstream: Rgb::hex(0xb180d7),
};
