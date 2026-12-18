use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use minicode_app_client::rules::appearance_prefs::{
    self as rules, ChatBackgroundScope, NewThreadBackgroundEffect,
};
use minicode_app_client::rules::paths::path_key;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::settings::PreferencesStore;
use crate::settings::appearance::Preferences;
use crate::settings::background_pixels::{png_bytes, read_image};

const BACKGROUNDS: &str = "monocode:project-chat-backgrounds";
type Records = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Background {
    pub path: String,
    pub empty_opacity: f32,
    pub session_opacity: f32,
    pub scope: ChatBackgroundScope,
    pub effect: NewThreadBackgroundEffect,
}

impl Background {
    pub fn from_global(global: &Preferences) -> Self {
        Self {
            path: String::new(),
            empty_opacity: global.empty_opacity,
            session_opacity: global.session_opacity,
            scope: rules::parse_chat_background_scope(Some(&global.background_scope)),
            effect: NewThreadBackgroundEffect::None,
        }
    }

    pub fn opacity(&self, empty: bool) -> f32 {
        if !empty && self.scope == ChatBackgroundScope::Empty {
            0.
        } else if empty {
            self.empty_opacity
        } else {
            self.session_opacity
        }
    }
}

pub struct OwnedImage {
    path: PathBuf,
    retained: bool,
}

impl OwnedImage {
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn write(directory: &Path, extension: &str, bytes: &[u8]) -> Result<Self, String> {
        fs::create_dir_all(directory)
            .map_err(|error| format!("Cannot create {}: {error}", directory.display()))?;
        let path = directory.join(format!(
            "project-image-{}.{}",
            uuid::Uuid::new_v4(),
            extension
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("Cannot create {}: {error}", path.display()))?;
        let image = Self {
            path,
            retained: false,
        };
        file.write_all(bytes).map_err(|error| {
            format!(
                "Cannot save project image {}: {error}",
                image.path.display()
            )
        })?;
        Ok(image)
    }

    fn retain(mut self) -> String {
        self.retained = true;
        self.path.to_string_lossy().into_owned()
    }
}

impl Drop for OwnedImage {
    fn drop(&mut self) {
        if !self.retained
            && let Err(error) = fs::remove_file(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "Removing unused project image {} failed: {error}",
                self.path.display()
            );
        }
    }
}

pub fn import_background(source: &Path, directory: &Path) -> Result<OwnedImage, String> {
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !["png", "jpg", "jpeg", "gif", "webp"].contains(&extension.as_str()) {
        return Err("Background must be a PNG, JPG, GIF, or WebP image.".into());
    }
    let pixels = read_image(source)?;
    OwnedImage::write(directory, "png", &png_bytes(pixels)?)
}

#[must_use]
pub struct AssetChange {
    pub path: Option<String>,
    pub cleanup_error: Option<String>,
}

pub struct ProjectAssets {
    settings: PreferencesStore,
    pub backgrounds_dir: PathBuf,
    backgrounds: Result<Records, String>,
}

impl ProjectAssets {
    pub fn new(settings: PreferencesStore, root: &Path) -> Self {
        let backgrounds = read_records(&settings.borrow(), BACKGROUNDS);
        Self {
            settings,
            backgrounds_dir: root.join("project-chat-backgrounds"),
            backgrounds,
        }
    }

    pub fn problem(&self) -> Option<String> {
        self.backgrounds.as_ref().err().cloned()
    }

    pub fn background(
        &self,
        project: &str,
        global: &Preferences,
    ) -> Result<Option<Background>, String> {
        let Some(value) = self
            .backgrounds
            .as_ref()
            .map_err(Clone::clone)?
            .get(path_key(project))
        else {
            return Ok(None);
        };
        let Some(path) = value
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
        else {
            return Ok(None);
        };
        let opacity = |key: &str, fallback: f32| {
            value
                .get(key)
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite())
                .map(|value| rules::normalize_chat_background_opacity(Some(value)) as f32)
                .unwrap_or(fallback)
        };
        let scope = value
            .get("scope")
            .and_then(Value::as_str)
            .filter(|scope| matches!(*scope, "all" | "empty"))
            .unwrap_or(&global.background_scope);
        Ok(Some(Background {
            path: path.into(),
            empty_opacity: opacity("emptyOpacity", global.empty_opacity),
            session_opacity: opacity("sessionOpacity", global.session_opacity),
            scope: rules::parse_chat_background_scope(Some(scope)),
            effect: rules::parse_new_thread_background_effect(
                value.get("effect").and_then(Value::as_str),
            ),
        }))
    }

    pub fn save_background(
        &mut self,
        project: &str,
        image: OwnedImage,
        mut controls: Background,
    ) -> Result<AssetChange, String> {
        controls.path = image.path().to_string_lossy().into_owned();
        let old = self
            .write_record(
                project,
                Some(serde_json::to_value(&controls).map_err(|error| error.to_string())?),
            )?
            .and_then(background_path);
        image.retain();
        Ok(self.changed(Some(controls.path), old))
    }

    pub fn change_background(&mut self, project: &str, controls: Background) -> Result<(), String> {
        if controls.path.trim().is_empty() {
            return Err("Choose a project background image before saving its controls.".into());
        }
        self.write_record(
            project,
            Some(serde_json::to_value(controls).map_err(|error| error.to_string())?),
        )?;
        Ok(())
    }

    pub fn clear_background(&mut self, project: &str) -> Result<AssetChange, String> {
        let old = self.write_record(project, None)?.and_then(background_path);
        Ok(self.changed(None, old))
    }

    fn write_record(
        &mut self,
        project: &str,
        value: Option<Value>,
    ) -> Result<Option<Value>, String> {
        if project.is_empty() || project.starts_with(crate::scope::REMOTE_PATH_PREFIX) {
            return Err("Project images stay on this device. Choose a local project.".into());
        }
        let mut settings = self.settings.borrow_mut();
        let mut records = read_records(&settings, BACKGROUNDS)?;
        let previous = match value {
            Some(value) => records.insert(path_key(project).into(), value),
            None => records.remove(path_key(project)),
        };
        settings.set(
            BACKGROUNDS,
            &serde_json::to_string(&records).map_err(|error| error.to_string())?,
        )?;
        self.backgrounds = Ok(records);
        Ok(previous)
    }

    fn changed(&self, path: Option<String>, old: Option<String>) -> AssetChange {
        let cleanup_error = old
            .filter(|old| Some(old.as_str()) != path.as_deref())
            .and_then(|old| self.remove_unused(&old).err());
        AssetChange {
            path,
            cleanup_error,
        }
    }

    fn remove_unused(&self, path: &str) -> Result<(), String> {
        let backgrounds = self.backgrounds.as_ref().map_err(Clone::clone)?;
        if backgrounds
            .values()
            .any(|value| value.get("path").and_then(Value::as_str) == Some(path))
        {
            return Ok(());
        }
        let image = Path::new(path);
        if image.parent() != Some(&self.backgrounds_dir) {
            return Ok(());
        }
        match fs::remove_file(image) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!(
                "The image setting was saved, but removing unused image {} failed: {error}. Remove this unused file from the project image folder.",
                image.display()
            )),
        }
    }
}

fn read_records(settings: &crate::device::DeviceSettings, key: &str) -> Result<Records, String> {
    settings.get(key).map(|raw| serde_json::from_str(raw).map_err(|error| format!("Cannot read project image setting {key}: {error}. Repair that setting and reopen the app."))).unwrap_or_else(|| Ok(BTreeMap::new()))
}

fn background_path(value: Value) -> Option<String> {
    value.get("path").and_then(Value::as_str).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceSettings;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn store(root: &Path) -> ProjectAssets {
        ProjectAssets::new(
            Rc::new(RefCell::new(DeviceSettings::load(
                &root.join("preferences"),
            ))),
            root,
        )
    }

    fn source(root: &Path) -> PathBuf {
        let source = root.join("source.png");
        image::RgbaImage::new(2, 2)
            .save(&source)
            .expect("synthetic background");
        source
    }

    fn controls() -> Background {
        Background::from_global(&Preferences::default())
    }

    #[test]
    fn replacing_a_background_removes_only_its_owned_copy_not_another_project_or_the_original() {
        let root = tempfile::tempdir().expect("isolated image data");
        let source = source(root.path());
        let mut assets = store(root.path());
        let first = assets
            .save_background(
                "/one/a-b/c",
                import_background(&source, &assets.backgrounds_dir).expect("first import"),
                controls(),
            )
            .expect("first background")
            .path
            .expect("saved path");
        let other = assets
            .save_background(
                "/one/a/b-c",
                import_background(&source, &assets.backgrounds_dir).expect("other import"),
                controls(),
            )
            .expect("other background")
            .path
            .expect("other saved path");
        let next = assets
            .save_background(
                "/one/a-b/c/",
                import_background(&source, &assets.backgrounds_dir).expect("new import"),
                controls(),
            )
            .expect("new background");
        assert!(!Path::new(&first).exists());
        assert!(Path::new(&other).is_file());
        assert!(source.is_file());
        assert!(next.cleanup_error.is_none());
        assert_eq!(
            store(root.path())
                .background("/one/a-b/c", &Preferences::default())
                .expect("read background")
                .map(|background| background.path),
            next.path
        );
        let cleared = assets
            .clear_background("/one/a-b/c")
            .expect("clear background");
        assert!(cleared.path.is_none() && cleared.cleanup_error.is_none());
        assert!(Path::new(&other).is_file());
    }

    #[test]
    fn a_rejected_preference_write_keeps_the_old_background_and_discards_the_unsaved_image() {
        let root = tempfile::tempdir().expect("isolated preference failure");
        let source = source(root.path());
        let mut assets = store(root.path());
        let old = assets
            .save_background(
                "/p",
                import_background(&source, &assets.backgrounds_dir).expect("import"),
                controls(),
            )
            .expect("save")
            .path
            .expect("saved path");
        fs::create_dir(root.path().join("preferences/device-settings.json.tmp"))
            .expect("block staged write");
        let image = import_background(&source, &assets.backgrounds_dir).expect("next import");
        let uncommitted = image.path().to_owned();
        assert!(assets.save_background("/p", image, controls()).is_err());
        assert!(!uncommitted.exists());
        assert!(Path::new(&old).is_file());
        let saved = |assets: &ProjectAssets| {
            assets
                .background("/p", &Preferences::default())
                .expect("stored background")
                .map(|background| background.path)
        };
        assert_eq!(saved(&assets), Some(old.clone()));
        assert_eq!(saved(&store(root.path())), Some(old));
    }

    #[test]
    fn an_abandoned_import_leaves_no_app_owned_file() {
        let root = tempfile::tempdir().expect("isolated abandoned import");
        let image =
            import_background(&source(root.path()), &root.path().join("managed")).expect("import");
        let path = image.path().to_owned();
        drop(image);
        assert!(!path.exists());
    }

    #[test]
    fn project_backgrounds_inherit_missing_controls_but_not_the_global_effect() {
        let root = tempfile::tempdir().expect("isolated background settings");
        let mut assets = store(root.path());
        assets.settings.borrow_mut().set(BACKGROUNDS, &serde_json::json!({"/p": {"path": "  /image.png  ", "emptyOpacity": 2., "scope": "unknown", "effect": "unknown"}}).to_string()).expect("partial project settings");
        assets.backgrounds = read_records(&assets.settings.borrow(), BACKGROUNDS);
        let global = Preferences {
            empty_opacity: 0.4,
            session_opacity: 0.3,
            background_scope: "empty".into(),
            background_effect: "gradient-blur".into(),
            ..Preferences::default()
        };
        let background = assets
            .background("/p/", &global)
            .expect("read background")
            .expect("override");
        assert_eq!(background.path, "/image.png");
        assert_eq!(
            background.empty_opacity,
            rules::CHAT_BACKGROUND_OPACITY_MAX as f32
        );
        assert_eq!(background.session_opacity, global.session_opacity);
        assert_eq!(background.effect, NewThreadBackgroundEffect::None);
        assert_eq!(background.scope, ChatBackgroundScope::Empty);
        assert_eq!(background.opacity(false), 0.);
    }

    #[test]
    fn a_malformed_image_map_is_not_silently_replaced() {
        let root = tempfile::tempdir().expect("isolated invalid image map");
        let mut assets = store(root.path());
        assets
            .settings
            .borrow_mut()
            .set(BACKGROUNDS, "not JSON")
            .expect("invalid project data");
        let image =
            import_background(&source(root.path()), &assets.backgrounds_dir).expect("import");
        let path = image.path().to_owned();
        let error = assets
            .save_background("/p", image, controls())
            .err()
            .expect("refused write");
        assert!(error.contains(BACKGROUNDS));
        assert_eq!(assets.settings.borrow().get(BACKGROUNDS), Some("not JSON"));
        assert!(!path.exists());
    }

    #[test]
    fn a_logo_format_is_not_a_background() {
        let root = tempfile::tempdir().expect("isolated background format");
        let path = root.path().join("logo.svg");
        fs::write(&path, b"<svg/>").expect("synthetic svg");
        assert_eq!(
            import_background(&path, &root.path().join("managed")).err(),
            Some("Background must be a PNG, JPG, GIF, or WebP image.".into())
        );
    }
}
