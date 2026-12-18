use std::path::PathBuf;

use gpui::Context;

use crate::settings::{Settings, store};

pub struct Prefs {
    settings: Settings,
    path: PathBuf,
    pub error: Option<String>,
}

impl Prefs {
    pub fn load(path: PathBuf) -> Self {
        Self {
            settings: store::load(&path),
            path,
            error: None,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn change(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let before = self.settings.clone();
        change(&mut self.settings);
        if self.settings == before {
            return;
        }
        self.error = store::save(&self.path, &self.settings).err().map(|error| {
            format!(
                "Settings could not be saved to {}: {error}",
                self.path.display()
            )
        });
        cx.notify();
    }
}
