use std::borrow::Cow;

use gpui::{AnyElement, Hsla, Pixels, div, img, prelude::*, svg};

const GITHUB_PATH: &str = "minicode/forge/github.svg";
const GITLAB_PATH: &str = "minicode/forge/gitlab.svg";
const GITHUB: &[u8] = include_bytes!("../assets/forge/github.svg");
const GITLAB: &[u8] = include_bytes!("../assets/forge/gitlab.svg");

pub fn forge_mark(provider: &str, side: Pixels, color: Hsla) -> AnyElement {
    match provider {
        "github" => svg()
            .path(GITHUB_PATH)
            .size(side)
            .flex_shrink_0()
            .text_color(color)
            .into_any_element(),
        "gitlab" => img(GITLAB_PATH)
            .size(side)
            .flex_shrink_0()
            .into_any_element(),
        _ => div().size(side).flex_shrink_0().into_any_element(),
    }
}

pub fn load_asset(path: &str) -> Option<Cow<'static, [u8]>> {
    match path {
        GITHUB_PATH => Some(Cow::Borrowed(GITHUB)),
        GITLAB_PATH => Some(Cow::Borrowed(GITLAB)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource;

    use crate::icon::IconAssets;

    #[test]
    fn both_forge_marks_load_through_the_app_asset_source() {
        for path in [super::GITHUB_PATH, super::GITLAB_PATH] {
            let svg = IconAssets.load(path).expect("loads").expect("is served");
            assert!(svg.starts_with(b"<svg"), "{path} is an svg");
        }
    }

    const DESKTOP_MARKS: &str = include_str!("../assets/forge/paths.txt");

    fn paths(svg: &str) -> Vec<&str> {
        svg.split("d=\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect()
    }

    #[test]
    fn both_forge_marks_draw_the_desktop_apps_paths() {
        let marks =
            [super::GITLAB, super::GITHUB].map(|svg| std::str::from_utf8(svg).expect("utf-8"));
        let native = marks.iter().flat_map(|svg| paths(svg)).collect::<Vec<_>>();
        assert_eq!(native, paths(DESKTOP_MARKS));
        assert!(super::load_asset("minicode/forge/bitbucket.svg").is_none());
    }
}
