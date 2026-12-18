use std::io;
use std::path::{Path, PathBuf};

use minicode_harness::admission::NATIVE_PLACE;
use minicode_harness::api::HarnessRegistry;
use minicode_protocol::HarnessId;
use minicode_protocol::accounts::{AccountPlace, PlaceLogin};

use super::Provider;
use super::env::AccountsEnv;
use super::error::AccountsError;

pub(crate) const PI: &str = "@pi";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub id: String,
    pub path: PathBuf,
}

pub(crate) fn place_path(
    env: &AccountsEnv,
    provider: Provider,
    id: &str,
) -> Result<PathBuf, AccountsError> {
    let login_place = (id.starts_with('@')
        && !matches!(provider, Provider::Opencode | Provider::Antigravity))
    .then(|| env.login_place_folder(id))
    .flatten();
    let path = if let Some(path) = login_place {
        path
    } else if id == NATIVE_PLACE {
        env.native_folder(provider)
            .ok_or_else(|| AccountsError::UnknownPlace {
                provider,
                id: id.to_owned(),
            })?
    } else {
        return Err(AccountsError::UnknownPlace {
            provider,
            id: id.to_owned(),
        });
    };
    env.guard_live(&path)?;
    Ok(path)
}

pub async fn existing_place(
    env: &AccountsEnv,
    provider: Provider,
    id: &str,
) -> Result<PathBuf, AccountsError> {
    let path = place_path(env, provider, id)?;
    if id != NATIVE_PLACE && !is_directory(&path).await? {
        return Err(AccountsError::UnknownPlace {
            provider,
            id: id.to_owned(),
        });
    }
    Ok(path)
}

pub(crate) async fn places(
    env: &AccountsEnv,
    provider: Provider,
) -> Result<Vec<Place>, AccountsError> {
    let mut result = vec![Place {
        id: NATIVE_PLACE.to_owned(),
        path: place_path(env, provider, NATIVE_PLACE)?,
    }];
    if matches!(provider, Provider::Opencode | Provider::Antigravity) {
        return Ok(result);
    }
    let pi = place_path(env, provider, PI)?;
    if is_directory(&pi).await? {
        result.push(Place {
            id: PI.to_owned(),
            path: pi,
        });
    }
    Ok(result)
}

async fn is_directory(path: &Path) -> Result<bool, AccountsError> {
    match tokio::fs::metadata(path).await {
        Ok(meta) => Ok(meta.is_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(AccountsError::io("inspect", path, error)),
    }
}

pub(crate) fn place_harness(
    harnesses: &HarnessRegistry,
    provider: Provider,
    id: &str,
) -> HarnessId {
    harnesses
        .for_login_place(id)
        .map_or_else(|| provider.harness(), |harness| harness.descriptor().id)
}

pub(crate) fn spawnable(id: &str) -> bool {
    !id.starts_with('@')
}

pub(crate) fn place_view(
    harnesses: &HarnessRegistry,
    provider: Provider,
    place: &Place,
    live_sessions: u32,
    login: Option<PlaceLogin>,
) -> AccountPlace {
    let label = match place.id.strip_prefix('@') {
        Some(name) => name.to_owned(),
        None => place
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    AccountPlace {
        id: place.id.clone(),
        provider: provider.into(),
        path: place.path.to_string_lossy().into_owned(),
        native: place.id == NATIVE_PLACE,
        live_sessions,
        login,
        harness: place_harness(harnesses, provider, &place.id),
        label,
        spawnable: spawnable(&place.id),
        unavailable: None,
    }
}
