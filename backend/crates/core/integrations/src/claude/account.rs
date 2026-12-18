use std::ffi::OsStr;

use minicode_harness::api::{AccountBinding, AccountEnv, point_at_place};
use minicode_kernel::EnvMap;

const FOLDER_VARIABLES: [&str; 2] = [super::CONFIG_DIR, super::SECURE_STORAGE_DIR];

const FOREIGN_CREDENTIALS: [&str; 3] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

const OAUTH_TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";

pub(super) struct ClaudeAccountEnv;

impl AccountEnv for ClaudeAccountEnv {
    fn apply(&self, binding: Option<&AccountBinding>, env: &mut EnvMap) {
        match binding.and_then(|binding| binding.folder.as_ref()) {
            None => {
                for key in FOLDER_VARIABLES {
                    env.0.remove(OsStr::new(key));
                }
            }
            Some(folder) => point_at_place(env, folder, &FOLDER_VARIABLES, &FOREIGN_CREDENTIALS),
        }
        if let Some(token) = binding.and_then(|binding| binding.oauth_token.as_ref()) {
            env.0.insert(OAUTH_TOKEN.into(), token.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::test_helpers::{env_of, env_var as var};

    fn dirty() -> EnvMap {
        env_of(&[
            ("PATH", "/bin"),
            ("CLAUDE_CONFIG_DIR", "/inherited"),
            ("CLAUDE_SECURESTORAGE_CONFIG_DIR", "/inherited"),
            ("ANTHROPIC_API_KEY", "sk-ant-foreign"),
            ("ANTHROPIC_AUTH_TOKEN", "foreign-auth"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "foreign-oauth"),
        ])
    }

    fn binding(folder: Option<&str>, token: Option<&str>) -> AccountBinding {
        AccountBinding {
            account_id: None,
            resume: None,
            usage: None,
            place_id: "work".into(),
            folder: folder.map(PathBuf::from),
            oauth_token: token.map(String::from),
        }
    }

    #[test]
    fn a_named_place_points_at_its_folder_and_drops_foreign_credentials() {
        let mut named = dirty();
        ClaudeAccountEnv.apply(
            Some(&binding(Some("/home/u/.claude-work"), None)),
            &mut named,
        );
        for key in FOLDER_VARIABLES {
            assert_eq!(var(&named, key), Some("/home/u/.claude-work"), "{key}");
        }
        for key in FOREIGN_CREDENTIALS {
            assert_eq!(var(&named, key), None, "{key}");
        }
        assert_eq!(var(&named, "PATH"), Some("/bin"));

        for native in [None, Some(binding(None, None))] {
            let mut env = dirty();
            ClaudeAccountEnv.apply(native.as_ref(), &mut env);
            for key in FOLDER_VARIABLES {
                assert_eq!(var(&env, key), None, "{key}");
            }
            assert_eq!(var(&env, "ANTHROPIC_API_KEY"), Some("sk-ant-foreign"));
        }
    }

    #[test]
    fn a_token_account_sets_its_own_token() {
        let mut env = dirty();
        ClaudeAccountEnv.apply(
            Some(&binding(Some("/home/u/.claude-work"), Some("own-token"))),
            &mut env,
        );
        assert_eq!(var(&env, OAUTH_TOKEN), Some("own-token"));
        assert_eq!(var(&env, "ANTHROPIC_API_KEY"), None);
    }
}
