use gpui::Hsla;

const fn hsl(hue: f32, saturation: f32, lightness: f32) -> Hsla {
    Hsla {
        h: hue / 360.,
        s: saturation / 100.,
        l: lightness / 100.,
        a: 1.,
    }
}

pub const PROJECT_COLORS: [Hsla; 9] = [
    hsl(210., 8., 58.),
    hsl(211., 92., 62.),
    hsl(12., 80., 58.),
    hsl(45., 90., 55.),
    hsl(142., 55., 50.),
    hsl(330., 70., 62.),
    hsl(280., 55., 62.),
    hsl(175., 55., 48.),
    hsl(25., 85., 58.),
];
