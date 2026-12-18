use gpui::{Hsla, Rgba};
use minicode_theme::{MiniMode, minibot_tokens};

const CHANNEL: f32 = 0.5 / 255.;

fn css_rgba(name: &str) -> [f32; 4] {
    let css = include_str!("minibot-tints.css");
    let prefix = format!("--{name}: rgba(");
    let start = css
        .find(&prefix)
        .unwrap_or_else(|| panic!("{name} in tokens.css"))
        + prefix.len();
    let body = &css[start..start + css[start..].find(')').expect("a closing paren")];
    let parts: Vec<f32> = body
        .split(',')
        .map(|part| part.trim().parse().expect("a number"))
        .collect();
    [parts[0] / 255., parts[1] / 255., parts[2] / 255., parts[3]]
}

fn channels(color: Hsla) -> [f32; 4] {
    let Rgba { r, g, b, a } = color.into();
    [r, g, b, a]
}

mod minibot_tints {
    use super::*;

    #[test]
    fn both_tints_match_minibots_css_in_both_modes() {
        for mode in [MiniMode::Night, MiniMode::Day] {
            let tokens = minibot_tokens(mode);
            for (name, color) in [
                ("tint-dark", tokens.tint_dark),
                ("tint-light", tokens.tint_light),
            ] {
                let (css, rust) = (css_rgba(name), channels(color));
                assert!(
                    css.iter()
                        .zip(rust)
                        .all(|(css, rust)| (css - rust).abs() <= CHANNEL),
                    "{mode:?} {name}: Rust {rust:?}, CSS {css:?}"
                );
            }
        }
    }
}
