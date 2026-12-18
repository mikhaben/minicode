use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

use minicode_harness::api::HarnessError;
use minicode_kernel::EnvMap;

use super::slot::{KEY_FILE, TOKEN_FILE};

pub(crate) const DEFAULT_APP_DIR: &str = "antigravity-cli";
const GEMINI: &str = ".gemini";
const FILE_TOKENS: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
const REMOTE_SHELL: &str = "SSH_CONNECTION";
const LOCAL_REMOTE_SHELL: &str = "127.0.0.1 0 127.0.0.1 0";
const NO_AUTO_UPDATE: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";
const API_KEY: &str = "GEMINI_API_KEY";
pub(crate) const KEY_METHOD: &str = "gemini-api-key";

pub(super) fn key_refused() -> HarnessError {
    HarnessError::NotAuthenticated {
        hint: "agy refused the active Gemini API key. Replace the key in Accounts or activate \
               another account."
            .into(),
    }
}

const FOREIGN_CREDENTIALS: [&str; 10] = [
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "AGY_ADC_AUTH",
    "GEMINI_HOME",
    "ANTIGRAVITY_APP_DATA_DIR",
];

pub fn data_folder(_env: &EnvMap, home: &Path) -> PathBuf {
    home.join(GEMINI).join(DEFAULT_APP_DIR)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Login {
    Google,
    ApiKey,
}

#[derive(Debug)]
pub(super) struct Launch {
    pub args: Vec<OsString>,
    pub env: EnvMap,
    pub app_dir: &'static str,
    pub login: Login,
}

pub(super) async fn launch(env: &EnvMap) -> Result<Launch, HarnessError> {
    let key = match env
        .0
        .get(OsStr::new("HOME"))
        .filter(|home| !home.is_empty())
    {
        Some(home) => read_key(&data_folder(env, Path::new(home)).join(KEY_FILE)).await?,
        None => None,
    };
    let Some(key) = key else {
        let mut scoped = env.clone();
        scoped.0.insert(NO_AUTO_UPDATE.into(), "true".into());
        return Ok(Launch {
            args: vec!["acp".into()],
            env: scoped,
            app_dir: DEFAULT_APP_DIR,
            login: Login::Google,
        });
    };
    let mut scoped = env.clone();
    for name in FOREIGN_CREDENTIALS {
        scoped.0.remove(OsStr::new(name));
    }
    scoped.0.insert(FILE_TOKENS.into(), "true".into());
    scoped.0.insert(NO_AUTO_UPDATE.into(), "true".into());
    scoped.0.insert(API_KEY.into(), key.into());
    if !scoped.0.contains_key(OsStr::new(REMOTE_SHELL)) {
        scoped
            .0
            .insert(REMOTE_SHELL.into(), LOCAL_REMOTE_SHELL.into());
    }
    Ok(Launch {
        args: vec!["acp".into()],
        env: scoped,
        app_dir: DEFAULT_APP_DIR,
        login: Login::ApiKey,
    })
}

pub(super) fn private_home_env(env: &EnvMap, home: &Path) -> EnvMap {
    let mut scoped = env.clone();
    for name in FOREIGN_CREDENTIALS {
        scoped.0.remove(OsStr::new(name));
    }
    scoped.0.insert("HOME".into(), home.as_os_str().to_owned());
    scoped.0.insert(FILE_TOKENS.into(), "true".into());
    scoped.0.insert(NO_AUTO_UPDATE.into(), "true".into());
    scoped
        .0
        .insert(REMOTE_SHELL.into(), LOCAL_REMOTE_SHELL.into());
    scoped
}

pub(super) fn private_home_login(home: &Path) -> PathBuf {
    home.join(GEMINI).join(DEFAULT_APP_DIR).join(TOKEN_FILE)
}

async fn read_key(path: &Path) -> Result<Option<String>, HarnessError> {
    match tokio::fs::read_to_string(path).await {
        Ok(raw) => Ok(Some(raw.trim().to_owned()).filter(|key| !key.is_empty())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unreadable(path, &error)),
    }
}

fn unreadable(path: &Path, error: &io::Error) -> HarnessError {
    HarnessError::Failed {
        message: format!(
            "Minicode couldn't read {} to choose the Google account for agy, so it didn't start agy: {error}",
            path.display()
        ),
    }
}

#[cfg(test)]
#[path = "managed_tests.rs"]
mod tests;
