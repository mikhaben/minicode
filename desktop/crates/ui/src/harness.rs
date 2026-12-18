use std::borrow::Cow;

use gpui::{AnyElement, Hsla, Pixels, SharedString, div, img, prelude::*, svg};
use minicode_protocol::HarnessId;

const PREFIX: &str = "minicode/harness/";
const CLAUDE: &[u8] = include_bytes!("../assets/providers/claude.svg");
const CODEX: &[u8] = include_bytes!("../assets/providers/codex.svg");
const ANTIGRAVITY: &[u8] = include_bytes!("../assets/providers/antigravity.svg");
const MONO_OPEN: &str =
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-4 -4 37 37" fill="currentColor">"#;
const OPENCODE_PATHS: [&str; 1] = ["M20.4 5.8H8.8V23.2H20.4V5.8ZM26.2 29H3V0H26.2V29Z"];
const PI_PATHS: [&str; 2] = [
    "M1 1H22V14.4997H14.9998V21.2499H8.0002V28H1V1ZM8.0002 7.75014V14.4997H14.9998V7.75014H8.0002Z",
    "M22 15H28V28H22V15Z",
];

enum Mark {
    Colour(&'static [u8]),
    Mono(&'static [&'static str]),
    MonoFile(&'static [u8]),
}

fn mark(harness: &str) -> Option<Mark> {
    match harness {
        "claude" => Some(Mark::Colour(CLAUDE)),
        "codex" => Some(Mark::Colour(CODEX)),
        "opencode" => Some(Mark::Mono(&OPENCODE_PATHS)),
        "pi" => Some(Mark::Mono(&PI_PATHS)),
        "antigravity" => Some(Mark::MonoFile(ANTIGRAVITY)),
        _ => None,
    }
}

fn mono_svg(paths: &[&str]) -> String {
    let body = paths
        .iter()
        .map(|path| format!(r#"<path fill-rule="evenodd" d="{path}"/>"#))
        .collect::<String>();
    format!("{MONO_OPEN}{body}</svg>")
}

fn asset_path(harness: &str) -> SharedString {
    SharedString::from(format!("{PREFIX}{harness}.svg"))
}

pub fn harness_mark(harness: &HarnessId, side: Pixels, color: Hsla) -> AnyElement {
    let name = harness.as_str();
    match mark(name) {
        Some(Mark::Colour(_)) => img(asset_path(name))
            .size(side)
            .flex_shrink_0()
            .into_any_element(),
        Some(Mark::Mono(_) | Mark::MonoFile(_)) => svg()
            .path(asset_path(name))
            .size(side)
            .flex_shrink_0()
            .text_color(color)
            .into_any_element(),
        None => div().size(side).flex_shrink_0().into_any_element(),
    }
}

pub fn harness_mono_mark(harness: &HarnessId, side: Pixels, color: Hsla) -> AnyElement {
    let name = harness.as_str();
    match mark(name) {
        Some(_) => svg()
            .path(asset_path(name))
            .size(side)
            .flex_shrink_0()
            .text_color(color)
            .into_any_element(),
        None => div().size(side).flex_shrink_0().into_any_element(),
    }
}

pub fn load_asset(path: &str) -> Option<Cow<'static, [u8]>> {
    let file = path.strip_prefix(PREFIX)?;
    let harness = file.strip_suffix(".svg").unwrap_or(file);
    mark(harness).map(|mark| match mark {
        Mark::Colour(bytes) | Mark::MonoFile(bytes) => Cow::Borrowed(bytes),
        Mark::Mono(paths) => Cow::Owned(mono_svg(paths).into_bytes()),
    })
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource;

    use super::*;
    use crate::icon::{HugeIcon, IconAssets};

    const DESKTOP_MARKS: &str = include_str!("../assets/providers/mono-paths.txt");

    #[test]
    fn every_harness_the_desktop_draws_has_a_mark_that_loads() {
        for harness in ["claude", "codex", "opencode", "pi", "antigravity"] {
            let loaded = IconAssets
                .load(&asset_path(harness))
                .expect("loading a mark")
                .unwrap_or_else(|| panic!("{harness} has no mark"));
            let text = String::from_utf8_lossy(&loaded);
            assert!(text.starts_with("<svg"), "{harness}: {text}");
        }
        assert!(
            IconAssets
                .load(HugeIcon::Copy.path())
                .expect("loading a kit icon")
                .is_some(),
            "other assets still load"
        );
    }

    #[test]
    fn the_single_colour_marks_are_the_desktops_own_paths() {
        for path in OPENCODE_PATHS.iter().chain(PI_PATHS.iter()) {
            assert!(
                DESKTOP_MARKS.contains(&format!("d=\"{path}\"")),
                "HarnessIcon.tsx no longer draws {path}"
            );
        }
    }
}
