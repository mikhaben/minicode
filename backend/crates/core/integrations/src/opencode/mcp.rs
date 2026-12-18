use std::path::Path;

use serde_json::Value;

use super::config::config_files;
use minicode_harness::api::{McpConfig, McpPlace};
use minicode_harness::shared::mcp::{push_json_servers, read_json};
use minicode_kernel::error::BackendError;
use minicode_protocol::context::McpConnection;

pub(super) struct OpencodeMcp;

impl McpConfig for OpencodeMcp {
    fn discover(
        &self,
        place: &dyn McpPlace,
        project: &Path,
    ) -> Result<Vec<McpConnection>, BackendError> {
        let mut out = Vec::new();
        for (path, scope) in config_files(place.env(), place.home(), Some(project)) {
            add_file(&mut out, scope.name(), &path)?;
        }
        if let Some(text) = place
            .env()
            .0
            .get(std::ffi::OsStr::new("OPENCODE_CONFIG_CONTENT"))
            .and_then(|value| value.to_str())
            && let Ok(value) = minicode_harness::shared::jsonc::parse_jsonc(text)
        {
            add_source(
                &mut out,
                "inline",
                Path::new("env:OPENCODE_CONFIG_CONTENT"),
                &value,
            );
        }
        Ok(out)
    }
}

fn add_file(out: &mut Vec<McpConnection>, scope: &str, path: &Path) -> Result<(), BackendError> {
    let Some(value) = read_json(path)? else {
        return Ok(());
    };
    add_source(out, scope, path, &value);
    Ok(())
}

fn add_source(out: &mut Vec<McpConnection>, scope: &str, path: &Path, value: &Value) {
    let Some(Value::Object(servers)) = value.pointer("/mcp/servers") else {
        return;
    };
    push_json_servers(out, super::ID, scope, path, servers);
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::future::BoxFuture;
    use minicode_harness::api::McpCall;
    use minicode_kernel::EnvMap;
    use std::path::PathBuf;

    struct Place {
        home: PathBuf,
        env: EnvMap,
    }
    impl McpPlace for Place {
        fn home(&self) -> Option<&Path> {
            Some(&self.home)
        }
        fn env(&self) -> &EnvMap {
            &self.env
        }
        fn run(&self, _: McpCall) -> BoxFuture<'_, Result<String, BackendError>> {
            panic!("discovery must not execute a CLI")
        }
    }

    #[test]
    fn inline_mcp_discovery_inventories_servers_without_secrets_or_writes() {
        const NAME: &str = "opencode::mcp::tests::inline_mcp_discovery_inventories_servers_without_secrets_or_writes";
        if std::env::var_os("TA_ROOTED").is_none() {
            let root = tempfile::tempdir().expect("root");
            let result = std::process::Command::new(std::env::current_exe().expect("exe"))
                .args(["--exact", NAME, "--nocapture"])
                .env_clear()
                .env("TA_ROOTED", "1")
                .env("MINICODE_TEST", "1")
                .env("MINICODE_TEST_ROOT", root.path())
                .env("HOME", root.path())
                .output()
                .expect("rooted child");
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
            return;
        }
        let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").expect("root"));
        let project = root.join("project");
        std::fs::create_dir(&project).expect("project");
        let servers = serde_json::json!({"local":{"type":"local","command":["fake"],"environment":{"TOKEN":"private-secret"}}, "remote":{"url":"https://example.invalid","headers":{"Authorization":"Bearer private-secret"},"disabled":true}});
        let content = serde_json::json!({"mcp": {"timeout": {"startup": 5}, "servers": servers,
            "outside": {"type": "local", "command": ["other"]}}});
        let mut env = EnvMap::default();
        env.0
            .insert("OPENCODE_CONFIG_CONTENT".into(), content.to_string().into());
        let place = Place {
            home: root.clone(),
            env,
        };
        let found = OpencodeMcp.discover(&place, &project).expect("discovery");
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found
                .iter()
                .all(|s| s.scope == "inline" && s.config_path == "env:OPENCODE_CONFIG_CONTENT")
        );
        assert!(
            found
                .iter()
                .any(|s| s.name == "local" && s.transport == "local" && s.enabled)
        );
        assert!(
            found
                .iter()
                .any(|s| s.name == "remote" && s.transport == "http" && !s.enabled)
        );
        assert!(
            !serde_json::to_string(&found)
                .expect("serialize")
                .contains("private-secret")
        );
        assert_eq!(
            std::fs::read_dir(&project)
                .expect("unchanged project")
                .count(),
            0
        );
        assert!(!root.join(".config").exists() && !root.join(".local").exists());
    }
}
