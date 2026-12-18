use std::path::Path;

pub const NOTICE_FOLDER: &str = "licenses";

pub const NOTICES: [&str; 20] = [
    "LICENSE",
    "THIRD_PARTY_NOTICES.md",
    "backend/crates.NOTICE",
    "desktop/apps/minicode/crates.NOTICE",
    "desktop/apps/minibot/crates.NOTICE",
    "desktop/vendor/gpui-pre/LICENSE-APACHE",
    "desktop/vendor/syntaxmate/LICENSE",
    "desktop/crates/ui/assets/hugeicons.LICENSE",
    "desktop/crates/ui/assets/lucide.LICENSE",
    "desktop/crates/ui/assets/material-icons.LICENSE",
    "desktop/crates/ui/assets/websites/LobeHub.LICENSE",
    "desktop/crates/ui/assets/websites/SimpleIcons.LICENSE",
    "desktop/crates/ui/assets/websites/SOURCES.json",
    "desktop/crates/syntax/shiki.LICENSE",
    "desktop/crates/syntax/grammars.NOTICE",
    "desktop/crates/syntax/themes.NOTICE",
    "desktop/crates/editor/assets/native-format.LICENSE",
    "desktop/crates/editor/assets/completions.LICENSE",
    "desktop/apps/minibot/assets/fonts/inter/LICENSE",
    "desktop/apps/minibot/assets/fonts/ibm-plex-mono/LICENSE",
];

pub fn notice_resources(repo: &Path) -> Result<Vec<(String, String)>, String> {
    NOTICES
        .iter()
        .map(|path| {
            let source = repo.join(path);
            if !source.is_file() {
                return Err(format!(
                    "{}: missing {path}, which every package carries under {NOTICE_FOLDER}/; THIRD_PARTY_NOTICES.md lists them",
                    repo.display()
                ));
            }
            Ok((source.display().to_string(), format!("{NOTICE_FOLDER}/{path}")))
        })
        .collect()
}
