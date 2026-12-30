use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::ssh_prompts::SshPrompts;
use gpui::{App, AppContext, Entity, Global};

use super::PreferencesStore;
use super::appearance::Preferences;
use crate::device::DeviceSettings;
use crate::shortcuts::Shortcuts;

#[derive(Clone)]
pub struct SettingsRuntime {
    pub store: PreferencesStore,
    pub backgrounds: PathBuf,
    pub cache: PathBuf,
    pub shortcuts: Shortcuts,
    pub problem: Option<String>,
    pub prompts: Entity<SshPrompts>,
    pub skills_changes: Entity<super::remaining::skills_changes::SkillsChanges>,
    pub identity_failures: Vec<minicode_connection::identity::IdentityFailure>,
}

impl Global for SettingsRuntime {}

pub use crate::device::PREFERENCES_DIR;

pub fn init(data_root: &Path, cx: &mut App) {
    crate::app::install_app_hooks(cx);
    if cx.has_global::<SettingsRuntime>() {
        return;
    }
    let mut settings = DeviceSettings::load(&data_root.join(PREFERENCES_DIR));
    let mut problem = settings.take_problem();
    let prefs = match Preferences::load(&settings) {
        Ok(prefs) => prefs,
        Err(error) => {
            problem = Some(error);
            Preferences::default()
        }
    };
    prefs.apply(cx);
    let defaults = crate::shortcuts::default_bindings();
    let shortcuts = match Shortcuts::load(defaults.clone(), &settings) {
        Ok(shortcuts) => shortcuts,
        Err(error) => {
            problem = Some(error);
            Shortcuts::from_defaults(defaults)
        }
    };
    shortcuts.install(&shortcuts, cx);
    let prompts = cx.new(|_| SshPrompts::default());
    let skills_changes = cx.new(|_| super::remaining::skills_changes::SkillsChanges);
    let store = Rc::new(RefCell::new(settings));
    crate::project_appearance::init(store.clone(), data_root, cx);
    cx.set_global(super::remaining::local::Local::load(&store));
    let cache = data_root.join("cache");
    cx.set_global(minicode_app_core::video::VideoCacheDir(cache.clone()));
    cx.set_global(SettingsRuntime {
        store,
        backgrounds: data_root.join("backgrounds"),
        cache,
        shortcuts,
        problem,
        prompts,
        skills_changes,
        identity_failures: Vec::new(),
    });
}

pub fn prompts(cx: &App) -> Option<Entity<SshPrompts>> {
    cx.try_global::<SettingsRuntime>()
        .map(|runtime| runtime.prompts.clone())
}

#[cfg(test)]
mod tests {
    #[gpui::test]
    fn initialization_keeps_project_images_and_remaining_device_preferences(
        cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated settings initialization");
        let mut settings = crate::device::DeviceSettings::load(&root.path().join("preferences"));
        settings
            .set(super::super::remaining::local::NOTES, "false")
            .expect("synthetic saved preference");
        cx.update(|cx| {
            super::init(root.path(), cx);
            assert!(cx.has_global::<crate::project_appearance::ProjectImages>());
            assert!(!cx.global::<super::super::remaining::local::Local>().notes);
            assert!(cx.has_global::<super::SettingsRuntime>());
        });
    }
}
