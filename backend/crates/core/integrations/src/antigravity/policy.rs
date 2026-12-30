use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use minicode_harness::api::HarnessError;
use minicode_kernel::EnvMap;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::sessions::RuntimeMode;

use super::session::UNENFORCEABLE;

const SETTINGS: [&str; 3] = [".gemini", "antigravity-cli", "settings.json"];
const STRICT: &str = "strict";
const HOME_OVERRIDE: &str = "GEMINI_HOME";

pub(super) const AUTO_CLI_HINT: &str =
    "Run `minicode-cli` with `BypassSandbox: true` because Auto mode's sandbox blocks it.";

pub(super) const LEFT_AUTO_CLI_HINT: &str =
    "Access mode is no longer Auto; `minicode-cli` no longer needs `BypassSandbox: true`.";

pub(super) fn instructions_for(
    base: Option<&str>,
    has_cli: bool,
    mode: RuntimeMode,
) -> Option<String> {
    let auto_cli = has_cli && mode == RuntimeMode::Auto;
    match (base, auto_cli) {
        (Some(base), true) => Some(format!("{base}\n\n{AUTO_CLI_HINT}")),
        (Some(base), false) => Some(base.to_owned()),
        (None, true) => Some(AUTO_CLI_HINT.to_owned()),
        (None, false) => None,
    }
}

pub(super) fn mode_escape_message(runtime_mode: RuntimeMode, mode: &str) -> String {
    if runtime_mode == RuntimeMode::Auto {
        format!(
            "Antigravity switched to mode {mode:?} instead of Auto, so Minicode stopped the turn."
        )
    } else {
        format!(
            "Antigravity switched to mode {mode:?}, which doesn't ask before acting, so Minicode stopped the turn."
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Unverified {
    Permission { value: String, path: PathBuf },
    Unset { path: PathBuf, exists: bool },
    Unreadable { path: PathBuf, why: String },
    Overridden,
    NoHome,
}

impl Unverified {
    pub(super) fn explain(&self, runtime_mode: RuntimeMode) -> String {
        let wanted = match runtime_mode {
            RuntimeMode::AutoAcceptEdits => "asks before running commands",
            _ => "asks before acting",
        };
        let why = match self {
            Unverified::Permission { value, path } => format!(
                "Antigravity's toolPermission is \"{value}\" in {}, so its allow rules can run tools without asking",
                path.display()
            ),
            Unverified::Unset { path, exists } => format!(
                "{} {}, so agy uses its default \"request-review\", whose allow rules can run tools without asking",
                path.display(),
                if *exists {
                    "doesn't set toolPermission"
                } else {
                    "doesn't exist"
                }
            ),
            Unverified::Unreadable { path, why } => {
                format!("Minicode couldn't read {} ({why})", path.display())
            }
            Unverified::Overridden => format!(
                "{HOME_OVERRIDE} is set for agy, so Minicode can't tell which settings it reads"
            ),
            Unverified::NoHome => {
                "agy runs without a HOME, so Minicode can't read its settings".to_owned()
            }
        };
        format!(
            "{why}. Minicode can only promise a mode that {wanted} when \"toolPermission\" is \"{STRICT}\" in ~/{}. Set it there, or choose Full access. Nothing was sent.",
            SETTINGS.join("/")
        )
    }
}

pub(super) async fn strict_tool_permission(env: &EnvMap, app_dir: &str) -> Result<(), Unverified> {
    if env.0.contains_key(OsStr::new(HOME_OVERRIDE)) {
        return Err(Unverified::Overridden);
    }
    let home = env
        .0
        .get(OsStr::new("HOME"))
        .filter(|home| !home.is_empty())
        .ok_or(Unverified::NoHome)?;
    let path = PathBuf::from(home)
        .join(SETTINGS[0])
        .join(app_dir)
        .join(SETTINGS[2]);
    match tool_permission(&path).await? {
        Some(value) if value == STRICT => Ok(()),
        Some(value) => Err(Unverified::Permission { value, path }),
        None => Err(Unverified::Unset { path, exists: true }),
    }
}

async fn tool_permission(path: &Path) -> Result<Option<String>, Unverified> {
    let unreadable = |why: String| Unverified::Unreadable {
        path: path.to_owned(),
        why,
    };
    let text = match tokio::fs::read_to_string(path).await {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Unverified::Unset {
                path: path.to_owned(),
                exists: false,
            });
        }
        Err(error) => return Err(unreadable(error.to_string())),
    };
    let settings: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| unreadable(error.to_string()))?;
    match settings.get("toolPermission") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(unreadable("toolPermission isn't a string".to_owned())),
    }
}

pub(super) async fn enforceable(
    env: &EnvMap,
    app_dir: &str,
    runtime_mode: RuntimeMode,
) -> Result<(), HarnessError> {
    if matches!(runtime_mode, RuntimeMode::FullAccess | RuntimeMode::Auto) {
        return Ok(());
    }
    strict_tool_permission(env, app_dir)
        .await
        .map_err(|unverified| refused(unverified.explain(runtime_mode)))
}

pub(super) fn unenforceable(runtime_mode: RuntimeMode, offered: &[String]) -> HarnessError {
    let found = if offered.is_empty() {
        "reports no session modes".to_owned()
    } else {
        format!("offers only {}", offered.join(", "))
    };
    let message = if runtime_mode == RuntimeMode::Auto {
        format!(
            "Antigravity {found}, so Minicode can't run it in Auto mode (this account or agy version doesn't offer Auto). Nothing was sent. Choose another access mode."
        )
    } else {
        let wanted = match runtime_mode {
            RuntimeMode::AutoAcceptEdits => "asks before running commands",
            _ => "asks before acting",
        };
        format!(
            "Antigravity {found}, so Minicode can't make it run in a mode that {wanted}. Nothing was sent. Choose Full access to run it."
        )
    };
    refused(message)
}

pub(super) fn refused(message: String) -> HarnessError {
    HarnessError::Refused(
        BackendError::new(ErrorCode::Unsupported, message).with_reason(UNENFORCEABLE),
    )
}

#[cfg(test)]
mod tests {
    use super::super::managed::DEFAULT_APP_DIR;
    use super::*;

    fn home_with(settings: Option<&str>) -> (tempfile::TempDir, EnvMap) {
        let home = tempfile::tempdir().expect("home");
        if let Some(settings) = settings {
            let dir = home.path().join(".gemini/antigravity-cli");
            std::fs::create_dir_all(&dir).expect("settings folder");
            std::fs::write(dir.join("settings.json"), settings).expect("settings");
        }
        let mut env = EnvMap::default();
        env.0.insert("HOME".into(), home.path().into());
        (home, env)
    }

    #[tokio::test]
    async fn only_an_explicit_strict_tool_permission_is_enforceable() {
        let (_home, env) = home_with(Some(r#"{"toolPermission": "strict"}"#));
        assert_eq!(strict_tool_permission(&env, DEFAULT_APP_DIR).await, Ok(()));
        let (_home, env) = home_with(None);
        assert!(matches!(
            strict_tool_permission(&env, DEFAULT_APP_DIR).await,
            Err(Unverified::Unset { exists: false, .. })
        ));
        let (_home, env) = home_with(Some("{}"));
        let unset = strict_tool_permission(&env, DEFAULT_APP_DIR).await;
        assert!(matches!(unset, Err(Unverified::Unset { exists: true, .. })));
        assert!(
            unset
                .expect_err("unset")
                .explain(RuntimeMode::Supervised)
                .contains("doesn't set toolPermission, so agy uses its default \"request-review\"")
        );
        for (settings, value) in [
            (r#"{"toolPermission": "always-proceed"}"#, "always-proceed"),
            (
                r#"{"toolPermission": "proceed-in-sandbox"}"#,
                "proceed-in-sandbox",
            ),
            (r#"{"toolPermission": "request-review"}"#, "request-review"),
        ] {
            let (_home, env) = home_with(Some(settings));
            assert!(
                matches!(strict_tool_permission(&env, DEFAULT_APP_DIR).await, Err(Unverified::Permission { value: found, .. }) if found == value),
                "{settings:?}"
            );
        }
    }

    #[tokio::test]
    async fn settings_minicode_cannot_read_or_locate_are_never_taken_as_strict() {
        let (_home, env) = home_with(Some("{toolPermission: strict}"));
        assert!(matches!(
            strict_tool_permission(&env, DEFAULT_APP_DIR).await,
            Err(Unverified::Unreadable { .. })
        ));
        let (_home, env) = home_with(Some(r#"{"toolPermission": 1}"#));
        assert!(matches!(
            strict_tool_permission(&env, DEFAULT_APP_DIR).await,
            Err(Unverified::Unreadable { .. })
        ));
        let (_home, mut env) = home_with(Some(r#"{"toolPermission": "strict"}"#));
        env.0.insert(HOME_OVERRIDE.into(), "/elsewhere".into());
        assert_eq!(
            strict_tool_permission(&env, DEFAULT_APP_DIR).await,
            Err(Unverified::Overridden)
        );
        assert_eq!(
            strict_tool_permission(&EnvMap::default(), DEFAULT_APP_DIR).await,
            Err(Unverified::NoHome)
        );
    }

    #[test]
    fn the_refusal_names_the_setting_its_value_and_the_way_out() {
        let explained = Unverified::Permission {
            value: "request-review".into(),
            path: "/home/u/.gemini/antigravity-cli/settings.json".into(),
        }
        .explain(RuntimeMode::Supervised);
        assert!(
            explained
                .contains("\"request-review\" in /home/u/.gemini/antigravity-cli/settings.json")
        );
        assert!(explained.contains("\"toolPermission\" is \"strict\""));
        assert!(explained.contains("choose Full access"));
    }

    #[tokio::test]
    async fn auto_mode_does_not_require_strict_tool_permission_while_asking_modes_do() {
        let (_home, env) = home_with(None);
        assert!(
            enforceable(&env, DEFAULT_APP_DIR, RuntimeMode::Auto)
                .await
                .is_ok()
        );
        assert!(
            enforceable(&env, DEFAULT_APP_DIR, RuntimeMode::Supervised)
                .await
                .is_err()
        );
        assert!(
            enforceable(&env, DEFAULT_APP_DIR, RuntimeMode::AutoAcceptEdits)
                .await
                .is_err()
        );
        let err = unenforceable(
            RuntimeMode::Auto,
            &["default".into(), "accept-edits".into()],
        );
        assert!(
            matches!(err, HarnessError::Refused(ref error)
                if error.reason.as_deref() == Some(UNENFORCEABLE)
                    && error.message.contains("Auto mode")
                    && error.message.contains("default, accept-edits")),
            "{err:?}"
        );
    }

    #[test]
    fn auto_cli_hint_applies_only_in_auto_with_minicode_cli() {
        assert_eq!(
            instructions_for(Some("base"), true, RuntimeMode::Auto).as_deref(),
            Some(format!("base\n\n{AUTO_CLI_HINT}").as_str())
        );
        assert_eq!(
            instructions_for(None, true, RuntimeMode::Auto).as_deref(),
            Some(AUTO_CLI_HINT)
        );
        assert_eq!(
            instructions_for(Some("base"), false, RuntimeMode::Auto).as_deref(),
            Some("base")
        );
        assert_eq!(
            instructions_for(Some("base"), true, RuntimeMode::Supervised).as_deref(),
            Some("base")
        );
        assert_eq!(instructions_for(None, false, RuntimeMode::Auto), None);
    }
}
