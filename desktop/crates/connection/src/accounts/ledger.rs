use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use minicode_app_client::accounts::ResetIntent;
use minicode_protocol::accounts::{AccountProvider, UsageReport, UsageSource};

use crate::machines::MachineId;

const INVALID: &str =
    "Invalid saved Codex reset request cache. Check usage before starting a new operation.";
const UNCERTAIN: &str = "Codex reset-credit consumption may have completed. Check usage before starting a new operation.";
const CLAUDE_UNCERTAIN: &str = "Couldn't confirm the Claude reset went through. Check usage in a moment before using another reset.";
const GOOGLE_UNCERTAIN: &str = "Couldn't confirm the Google reset went through. Check usage in a moment before using another reset.";
const UNCERTAIN_PREFIX: &str = "uncertain:";

pub fn uncertain_text(provider: AccountProvider) -> &'static str {
    match provider {
        AccountProvider::Claude => CLAUDE_UNCERTAIN,
        AccountProvider::Antigravity => GOOGLE_UNCERTAIN,
        _ => UNCERTAIN,
    }
}

pub trait LedgerStore {
    fn load(&self) -> Result<Option<String>, String>;
    fn save(&self, value: &str) -> Result<(), String>;
}

#[derive(Clone, Default)]
pub struct MemoryLedger(Rc<RefCell<Option<String>>>);

impl LedgerStore for MemoryLedger {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.borrow().clone())
    }

    fn save(&self, value: &str) -> Result<(), String> {
        *self.0.borrow_mut() = Some(value.to_owned());
        Ok(())
    }
}

pub struct ResetLedger {
    store: Box<dyn LedgerStore>,
    env: Option<String>,
}

fn cache_place(provider: AccountProvider, place: &str) -> String {
    match provider {
        AccountProvider::Claude => format!("claude:{place}"),
        AccountProvider::Antigravity => format!("antigravity:{place}"),
        _ => place.to_owned(),
    }
}

fn resettable_place(source: &UsageSource) -> Option<String> {
    match source {
        UsageSource::Place {
            provider:
                provider @ (AccountProvider::Codex
                | AccountProvider::Claude
                | AccountProvider::Antigravity),
            place_id,
        } => Some(cache_place(*provider, place_id)),
        _ => None,
    }
}

impl ResetLedger {
    pub fn new(store: Box<dyn LedgerStore>, machine: &MachineId) -> Self {
        Self {
            store,
            env: (*machine != MachineId::local()).then(|| machine.0.clone()),
        }
    }

    fn read(&self) -> Result<BTreeMap<String, String>, String> {
        let values: BTreeMap<String, String> =
            serde_json::from_str(self.store.load()?.as_deref().unwrap_or("{}"))
                .map_err(|_| INVALID.to_owned())?;
        if values.values().any(String::is_empty) {
            return Err(INVALID.into());
        }
        Ok(values)
    }

    fn write(&self, values: &BTreeMap<String, String>) -> Result<(), String> {
        self.store
            .save(&serde_json::to_string(values).map_err(|_| INVALID.to_owned())?)
            .map_err(|error| format!("Cannot save the reset request locally. Free up app storage before trying again. {error}"))
    }

    fn slot(&self, place: &str, credit: Option<&str>) -> Result<String, String> {
        serde_json::to_string(&(self.env.as_deref(), place, credit)).map_err(|_| INVALID.to_owned())
    }

    pub fn begin(&self, intent: &ResetIntent) -> Result<String, String> {
        let mut values = self.read()?;
        let slot = self.slot(
            &cache_place(intent.provider, &intent.place_id),
            Some(&intent.credit),
        )?;
        if let Some(key) = values.get(&slot) {
            if key.starts_with(UNCERTAIN_PREFIX) {
                return Err(uncertain_text(intent.provider).into());
            }
            return Ok(key.clone());
        }
        if intent.key.is_empty() {
            return Err(INVALID.into());
        }
        values.insert(slot, intent.key.clone());
        self.write(&values)?;
        Ok(intent.key.clone())
    }

    pub fn settle(&self, intent: &ResetIntent, key: &str, uncertain: bool) -> Result<(), String> {
        let mut values = self.read()?;
        let slot = self.slot(
            &cache_place(intent.provider, &intent.place_id),
            Some(&intent.credit),
        )?;
        if values.get(&slot).map(String::as_str) != Some(key) {
            return Ok(());
        }
        if uncertain {
            values.insert(slot, format!("{UNCERTAIN_PREFIX}{key}"));
        } else {
            values.remove(&slot);
        }
        self.write(&values)
    }

    pub fn read_usage(&self, source: &UsageSource, report: &UsageReport) -> Result<(), String> {
        if report.failure.is_some() {
            return Ok(());
        }
        let Some(place) = resettable_place(source) else {
            return Ok(());
        };
        let mut values = self.read()?;
        let before = values.len();
        values.retain(|key, value| {
            if !value.starts_with(UNCERTAIN_PREFIX) {
                return true;
            }
            let Ok((machine, account, _)) =
                serde_json::from_str::<(Option<String>, String, Option<String>)>(key)
            else {
                return true;
            };
            machine != self.env || account != place
        });
        if values.len() != before {
            self.write(&values)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct ReadCursor(Option<Option<i64>>);

impl ReadCursor {
    pub fn changed(&mut self, report: &UsageReport) -> bool {
        let previous = self.0.replace(report.fetched_at);
        previous.is_some_and(|previous| previous != report.fetched_at)
    }
}
