use std::path::Path;

use super::ACCOUNT_FOLDER;
use minicode_harness::api::{McpConfig, McpPlace};
use minicode_harness::shared::mcp::{project_folders, read_text};
use minicode_kernel::error::BackendError;
use minicode_protocol::context::McpConnection;

pub(super) struct CodexMcp;

impl McpConfig for CodexMcp {
    fn discover(
        &self,
        place: &dyn McpPlace,
        project: &Path,
    ) -> Result<Vec<McpConnection>, BackendError> {
        let mut out = Vec::new();
        if let Some(home) = place.home() {
            let codex = ACCOUNT_FOLDER.resolve(place.env(), home);
            add_toml_servers(&mut out, "user", &codex.join("config.toml"))?;
        }
        for folder in project_folders(project, place.home()) {
            add_toml_servers(&mut out, "project", &folder.join(".codex/config.toml"))?;
        }
        Ok(out)
    }
}

fn add_toml_servers(
    out: &mut Vec<McpConnection>,
    scope: &str,
    path: &Path,
) -> Result<(), BackendError> {
    let Some(config) = read_text(path)?.and_then(|text| toml::from_str::<toml::Table>(&text).ok())
    else {
        return Ok(());
    };
    let Some(toml::Value::Table(servers)) = config.get("mcp_servers") else {
        return Ok(());
    };
    for (name, entry) in servers {
        let entry = entry.as_table();
        let url = entry.is_some_and(|entry| entry.contains_key("url"));
        let enabled = entry
            .and_then(|entry| entry.get("enabled"))
            .and_then(toml::Value::as_bool)
            != Some(false);
        out.push(McpConnection {
            provider: super::ID,
            name: name.clone(),
            scope: scope.to_owned(),
            config_path: path.to_string_lossy().into_owned(),
            transport: if url { "http" } else { "stdio" }.to_owned(),
            enabled,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_toml_reads_reject_special_files_and_preserve_overflow() {
        crate::test_helpers::rooted(
            "codex::mcp::tests::mcp_toml_reads_reject_special_files_and_preserve_overflow",
            |root| {
                let path = root.join("config.toml");
                crate::test_helpers::make_fifo(&path);
                let mut out = Vec::new();
                add_toml_servers(&mut out, "user", &path).expect("skip non-regular");
                assert!(out.is_empty());
                let cap = minicode_harness::shared::files::MAX_EXTERNAL_FILE_BYTES;
                crate::test_helpers::replace_fifo_with_sparse_file(&path, cap + 1);
                let error = add_toml_servers(&mut out, "user", &path).expect_err("visible limit");
                assert_eq!(error.code, minicode_kernel::error::ErrorCode::LimitExceeded);
                assert!(
                    error
                        .message
                        .ends_with(&format!("harness_file_bytes={cap}, asked for {}", cap + 1))
                );
            },
        );
    }
}
