use serde_json::{Map, Value};

use minicode_harness::admission::NATIVE_PLACE;
pub(crate) use minicode_harness::api::accounts::{BackupFile, LoginSlot, stamp};
use minicode_harness::api::accounts::{KnownLogin, SlotContext};

use super::Provider;
use super::env::AccountsEnv;
use super::error::AccountsError;
use super::places::{PI, place_path};
use super::records::Record;

pub(crate) fn slot(
    env: &AccountsEnv,
    provider: Provider,
    place_id: &str,
    records: &[Record],
) -> Result<Box<dyn LoginSlot>, AccountsError> {
    let dir = place_path(env, provider, place_id)?;
    let harness = if place_id.starts_with('@') {
        env.harnesses.for_login_place(place_id)
    } else {
        env.harnesses.for_account_provider(provider.as_str())
    };
    let ctx = SlotContext {
        provider: provider.as_str().to_owned(),
        place_id: place_id.to_owned(),
        native: place_id == NATIVE_PLACE
            && env
                .folders
                .effective(provider.harness())
                .is_some_and(|folder| folder.native),
        dir,
        env: env.variables.clone(),
        guard: env.live_guard(),
        clock: env.clock.clone(),
        known: known_logins(records),
    };
    harness
        .and_then(|harness| harness.login_slot(ctx))
        .ok_or_else(|| AccountsError::UnknownPlace {
            provider,
            id: place_id.to_owned(),
        })
}

pub(crate) fn known_logins(records: &[Record]) -> Vec<KnownLogin> {
    records
        .iter()
        .flat_map(|record| {
            let account = oauth_account(record);
            record
                .harness_marks
                .iter()
                .filter(|mark| mark.place_id == PI)
                .map(move |mark| KnownLogin {
                    access_sha: mark.access_sha.clone(),
                    refresh_sha: mark.refresh_sha.clone(),
                    oauth_account: account.clone(),
                })
        })
        .collect()
}

fn oauth_account(record: &Record) -> String {
    let mut ids = record.identity_key.split('/');
    let account = ids.next().unwrap_or_default();
    let organization = ids.next().unwrap_or_default();
    let identity = record.identity.as_ref();
    let mut fields = Map::new();
    fields.insert("accountUuid".to_owned(), account.into());
    fields.insert("organizationUuid".to_owned(), organization.into());
    fields.insert(
        "emailAddress".to_owned(),
        identity.and_then(|i| i.email.clone()).into(),
    );
    fields.insert(
        "displayName".to_owned(),
        identity.and_then(|i| i.name.clone()).into(),
    );
    fields.insert(
        "organizationType".to_owned(),
        identity
            .and_then(|i| i.plan.as_ref())
            .map(|plan| format!("claude_{}", plan.to_lowercase()))
            .into(),
    );
    fields.insert(
        "organizationName".to_owned(),
        identity.and_then(|i| i.organization.clone()).into(),
    );
    Value::Object(fields).to_string()
}
