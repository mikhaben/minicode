use gpui::App;
use minicode_connection::accounts::LedgerStore;

use crate::settings::PreferencesStore;

pub const KEY: &str = "monocode.codexResetRequests.v1";
const UNAVAILABLE: &str = "Device settings are unavailable; cannot save the reset request.";

pub struct DeviceLedger(Option<PreferencesStore>);

impl DeviceLedger {
    pub fn of(cx: &App) -> Box<dyn LedgerStore> {
        Box::new(Self(
            cx.try_global::<crate::settings::runtime::SettingsRuntime>()
                .map(|runtime| runtime.store.clone()),
        ))
    }
}

impl LedgerStore for DeviceLedger {
    fn load(&self) -> Result<Option<String>, String> {
        let store = self.0.as_ref().ok_or(UNAVAILABLE)?;
        Ok(store.borrow().get(KEY).map(str::to_owned))
    }

    fn save(&self, value: &str) -> Result<(), String> {
        let store = self.0.as_ref().ok_or(UNAVAILABLE)?;
        store
            .borrow_mut()
            .set(KEY, value)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
#[path = "reset_requests_tests.rs"]
mod tests;
