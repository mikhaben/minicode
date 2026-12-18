use minicode_harness::api::{AccountBinding, AccountEnv, point_at_place};
use minicode_kernel::EnvMap;

const HOME_VARIABLE: &str = super::ACCOUNT_FOLDER.env;

const FOREIGN_CREDENTIALS: [&str; 3] = ["OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"];

pub(super) struct CodexAccountEnv;

impl AccountEnv for CodexAccountEnv {
    fn apply(&self, binding: Option<&AccountBinding>, env: &mut EnvMap) {
        if let Some(folder) = binding.and_then(|binding| binding.folder.as_ref()) {
            point_at_place(env, folder, &[HOME_VARIABLE], &FOREIGN_CREDENTIALS);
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
            ("CODEX_HOME", "/inherited/.codex"),
            ("OPENAI_API_KEY", "sk-foreign"),
            ("CODEX_API_KEY", "foreign-codex-key"),
            ("CODEX_ACCESS_TOKEN", "foreign-token"),
        ])
    }

    fn place(folder: Option<&str>) -> AccountBinding {
        AccountBinding {
            account_id: None,
            resume: None,
            usage: None,
            place_id: "work".into(),
            folder: folder.map(PathBuf::from),
            oauth_token: Some("claude-only".into()),
        }
    }

    #[test]
    fn a_named_place_is_its_own_home_and_drops_foreign_credentials() {
        let mut named = dirty();
        CodexAccountEnv.apply(Some(&place(Some("/home/u/.codex-work"))), &mut named);
        assert_eq!(var(&named, HOME_VARIABLE), Some("/home/u/.codex-work"));
        for key in FOREIGN_CREDENTIALS {
            assert_eq!(var(&named, key), None, "{key}");
        }
        assert_eq!(var(&named, "PATH"), Some("/bin"));
        assert_eq!(var(&named, "CLAUDE_CODE_OAUTH_TOKEN"), None);

        for native in [None, Some(place(None))] {
            let mut env = dirty();
            CodexAccountEnv.apply(native.as_ref(), &mut env);
            assert_eq!(env, dirty(), "{native:?}");
        }
    }
}
