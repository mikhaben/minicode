use super::*;

#[cfg(test)]
#[path = "preferences_tests.rs"]
mod tests;

impl ModelPicker {
    pub(super) fn write_favorites(
        &mut self,
        favorites: Vec<FavoriteModel>,
        cx: &mut Context<Self>,
    ) {
        if !self.favorites_loaded {
            self.preference_error = Some(
                "The machine's favorites haven't loaded yet, so they can't be changed.".into(),
            );
            cx.notify();
            return;
        }
        self.preferences.update(cx, |data, cx| {
            data.set(SettingChange::ModelsFavorites(favorites), cx)
        });
        self.read_settings(cx);
    }
}
