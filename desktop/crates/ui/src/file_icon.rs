use std::collections::HashMap;
use std::sync::OnceLock;

use gpui::{AnyElement, IntoElement, Pixels, Styled, div, img};
use serde::Deserialize;

pub(crate) const ASSET_PREFIX: &str = "mi/";

#[derive(Deserialize)]
struct Table {
    files: HashMap<String, String>,
    exts: HashMap<String, String>,
    folders: HashMap<String, String>,
    svgs: HashMap<String, String>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/material-icons.json"))
            .expect("material-icons.json is written by desktop/scripts/export-icons.mjs")
    })
}

pub fn compound_extensions(name: &str) -> Vec<String> {
    let parts: Vec<&str> = name.split('.').collect();
    let start = usize::from(parts.first() == Some(&""));
    (start + 1..parts.len())
        .map(|index| parts[index..].join("."))
        .collect()
}

pub fn file_icon_name(name: &str) -> &'static str {
    let table = table();
    let key = name.to_lowercase();
    if let Some(icon) = table.files.get(&key) {
        return icon;
    }
    compound_extensions(&key)
        .iter()
        .find_map(|ext| table.exts.get(ext))
        .map_or("file", String::as_str)
}

pub(crate) fn load_asset(path: &str) -> Option<&'static [u8]> {
    let name = path.strip_prefix(ASSET_PREFIX)?.strip_suffix(".svg")?;
    table().svgs.get(name).map(|svg| svg.as_bytes())
}

pub fn folder_icon_name(name: &str) -> &'static str {
    table().folders.get(name).map_or("folder", String::as_str)
}

fn icon_asset(icon: &str) -> Option<String> {
    table()
        .svgs
        .contains_key(icon)
        .then(|| format!("{ASSET_PREFIX}{icon}.svg"))
}

pub fn file_icon_asset(name: &str) -> Option<String> {
    icon_asset(file_icon_name(name))
}

fn icon_image(asset: Option<String>, side: Pixels) -> AnyElement {
    match asset {
        Some(asset) => img(asset).size(side).flex_shrink_0().into_any_element(),
        None => div().size(side).flex_shrink_0().into_any_element(),
    }
}

pub fn file_type_icon(name: &str, side: Pixels) -> AnyElement {
    icon_image(file_icon_asset(name), side)
}

pub fn folder_icon_asset(name: &str, open: bool) -> Option<String> {
    let closed = folder_icon_name(name);
    if open {
        icon_asset(&format!("{closed}-open")).or_else(|| icon_asset(closed))
    } else {
        icon_asset(closed)
    }
}

pub fn folder_type_icon(name: &str, side: Pixels) -> AnyElement {
    icon_image(folder_icon_asset(name, false), side)
}

pub fn open_folder_type_icon(name: &str, side: Pixels) -> AnyElement {
    icon_image(folder_icon_asset(name, true), side)
}

#[cfg(test)]
mod tests {
    use super::{
        compound_extensions, file_icon_asset, file_icon_name, folder_icon_asset, folder_icon_name,
        icon_asset, load_asset, table,
    };

    #[test]
    fn an_open_folder_takes_its_open_glyph_and_an_unknown_one_the_plain_open_folder() {
        assert_eq!(
            folder_icon_asset("src", true).as_deref(),
            icon_asset("folder-src-open").as_deref()
        );
        assert!(
            folder_icon_asset("src", true)
                .is_some_and(|asset| asset.ends_with("folder-src-open.svg"))
        );
        assert!(
            folder_icon_asset("zzz-unknown", true)
                .is_some_and(|asset| asset.ends_with("folder-open.svg"))
        );
        assert!(
            folder_icon_asset("src", false).is_some_and(|asset| asset.ends_with("folder-src.svg"))
        );
    }

    #[test]
    fn names_then_compound_extensions_then_the_plain_file() {
        assert_eq!(
            file_icon_name("Package.JSON"),
            table().files["package.json"]
        );
        assert_eq!(file_icon_name("Cargo.toml"), "toml");
        assert_eq!(file_icon_name("main.rs"), "rust");
        assert_eq!(file_icon_name("code.ts"), "typescript");
        assert_eq!(file_icon_name("index.d.ts"), table().exts["d.ts"]);
        assert_eq!(file_icon_name("no-extension"), "file");
    }

    #[test]
    fn compound_extensions_run_from_longest_to_shortest_and_skip_a_leading_dot() {
        assert_eq!(compound_extensions("a.d.ts"), ["d.ts", "ts"]);
        assert_eq!(compound_extensions(".eslintrc.json"), ["json"]);
        assert!(compound_extensions("README").is_empty());
    }

    #[test]
    fn an_icon_the_pack_names_but_does_not_ship_draws_blank_like_the_desktop() {
        assert_eq!(file_icon_name("instructions.md"), "instructions");
        assert_eq!(file_icon_asset("instructions.md"), None);
        assert_eq!(file_icon_asset("main.rs").as_deref(), Some("mi/rust.svg"));
        assert_eq!(
            file_icon_asset("no-extension").as_deref(),
            Some("mi/file.svg")
        );
        assert!(load_asset("icons/lucide/x.svg").is_none());
    }

    #[test]
    fn a_folder_takes_the_packs_answer_for_its_exact_spelling_and_else_the_plain_folder() {
        for (name, icon) in [
            ("src", "folder-src"),
            ("_src", "folder-src"),
            (".github", "folder-github"),
            ("__tests__", "folder-test"),
            ("node_modules", "folder-node"),
            ("Src", "folder"),
            ("whatever", "folder"),
        ] {
            assert_eq!(folder_icon_name(name), icon, "{name}");
            assert!(icon_asset(icon).is_some(), "{icon} ships");
        }
    }
}
