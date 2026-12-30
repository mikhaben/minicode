use std::path::{Path, PathBuf};

use serde_json::Value;

use minicode_harness::api::{McpConfig, McpPlace, SkillRoot, user_agents_skill_root};
use minicode_harness::shared::mcp::{push_json_servers, read_json};
use minicode_kernel::error::BackendError;
use minicode_protocol::context::{McpConnection, SkillScope};

const GEMINI: &str = ".gemini";
const USER_SKILLS: [&str; 3] = ["config/skills", "antigravity-cli/skills", "skills"];
const WORKSPACE_SKILLS: [&str; 3] = [".agents/skills", ".gemini/skills", ".agent/skills"];
const USER_MCP: &str = "config/mcp_config.json";
const WORKSPACE_MCP: &str = ".agents/mcp_config.json";

pub(super) fn skill_roots(folders: &[PathBuf], home: Option<&Path>) -> Vec<SkillRoot> {
    let in_repository = folders
        .last()
        .is_some_and(|folder| folder.join(".git").exists());
    let workspace = if in_repository {
        folders
    } else {
        &folders[..folders.len().min(1)]
    };
    let mut roots = Vec::new();
    for folder in workspace {
        for dir in WORKSPACE_SKILLS {
            roots.push(SkillRoot::new(folder.join(dir), SkillScope::Project));
        }
    }
    if let Some(home) = home {
        roots.extend(
            USER_SKILLS
                .iter()
                .map(|dir| SkillRoot::new(home.join(GEMINI).join(dir), SkillScope::User)),
        );
        roots.push(user_agents_skill_root(home));
    }
    roots
}

pub(super) struct AntigravityMcp;

impl McpConfig for AntigravityMcp {
    fn discover(
        &self,
        place: &dyn McpPlace,
        project: &Path,
    ) -> Result<Vec<McpConnection>, BackendError> {
        discover(place.home(), project)
    }
}

fn discover(home: Option<&Path>, project: &Path) -> Result<Vec<McpConnection>, BackendError> {
    let mut out = Vec::new();
    if let Some(home) = home {
        servers(&mut out, "user", &home.join(GEMINI).join(USER_MCP))?;
    }
    servers(&mut out, "project", &project.join(WORKSPACE_MCP))?;
    Ok(out)
}

fn servers(out: &mut Vec<McpConnection>, scope: &str, path: &Path) -> Result<(), BackendError> {
    if let Some(value) = read_json(path)?
        && let Some(Value::Object(servers)) = value.get("mcpServers")
    {
        push_json_servers(out, super::ID, scope, path, servers);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_skill_roots_span_every_folder_only_inside_a_repository() {
        let dir = tempfile::tempdir().expect("root");
        let folders = [dir.path().join("repo/app"), dir.path().join("repo")];
        let roots = |folders: &[PathBuf]| -> Vec<PathBuf> {
            skill_roots(folders, None)
                .into_iter()
                .map(|root| root.root)
                .collect()
        };
        assert_eq!(
            roots(&folders),
            [
                folders[0].join(".agents/skills"),
                folders[0].join(".gemini/skills"),
                folders[0].join(".agent/skills"),
            ]
        );
        std::fs::create_dir_all(folders[1].join(".git")).expect("repository");
        assert_eq!(
            roots(&folders),
            [
                folders[0].join(".agents/skills"),
                folders[0].join(".gemini/skills"),
                folders[0].join(".agent/skills"),
                folders[1].join(".agents/skills"),
                folders[1].join(".gemini/skills"),
                folders[1].join(".agent/skills"),
            ]
        );
        assert!(roots(&[]).is_empty());
    }

    #[test]
    fn user_and_workspace_configs_list_their_servers_with_remote_ones_as_http() {
        crate::test_helpers::rooted(
            "antigravity::discovery::tests::user_and_workspace_configs_list_their_servers_with_remote_ones_as_http",
            listed_servers,
        );
    }

    fn listed_servers(root: &Path) {
        let home = root.join("home");
        let project = root.join("work");
        std::fs::create_dir_all(home.join(".gemini/config")).expect("home config");
        std::fs::create_dir_all(project.join(".agents")).expect("workspace config");
        std::fs::write(
            home.join(".gemini/config/mcp_config.json"),
            r#"{"mcpServers": {"docs": {"serverUrl": "https://example.test/mcp"}, "off": {"command": "x", "disabled": true}}}"#,
        )
        .expect("user file");
        std::fs::write(
            project.join(".agents/mcp_config.json"),
            r#"{"mcpServers": {"db": {"command": "db-mcp", "args": ["--ro"]}}}"#,
        )
        .expect("workspace file");
        let found = discover(Some(&home), &project).expect("discovered");
        let view: Vec<_> = found
            .iter()
            .map(|server| {
                (
                    server.name.as_str(),
                    server.scope.as_str(),
                    server.transport.as_str(),
                    server.enabled,
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                ("docs", "user", "http", true),
                ("off", "user", "stdio", false),
                ("db", "project", "stdio", true)
            ]
        );
    }

    #[test]
    fn skills_come_from_the_documented_user_folders_and_the_workspace_up_to_its_repository() {
        let home = PathBuf::from("/h");
        let roots = skill_roots(&[PathBuf::from("/w/app"), PathBuf::from("/w")], Some(&home));
        let paths: Vec<_> = roots
            .iter()
            .map(|root| (root.root.to_string_lossy().into_owned(), root.scope))
            .collect();
        assert_eq!(
            paths,
            [
                ("/w/app/.agents/skills".to_owned(), SkillScope::Project),
                ("/w/app/.gemini/skills".to_owned(), SkillScope::Project),
                ("/w/app/.agent/skills".to_owned(), SkillScope::Project),
                ("/h/.gemini/config/skills".to_owned(), SkillScope::User),
                (
                    "/h/.gemini/antigravity-cli/skills".to_owned(),
                    SkillScope::User
                ),
                ("/h/.gemini/skills".to_owned(), SkillScope::User),
                ("/h/.agents/skills".to_owned(), SkillScope::User),
            ]
        );
    }

    #[test]
    fn workspace_skill_roots_include_agents_gemini_and_agent_skills() {
        let dir = tempfile::tempdir().expect("root");
        let folders = [dir.path().join("repo/app"), dir.path().join("repo")];
        std::fs::create_dir_all(folders[1].join(".git")).expect("repository");
        let roots: Vec<PathBuf> = skill_roots(&folders, None)
            .into_iter()
            .map(|root| root.root)
            .collect();
        assert_eq!(
            roots,
            [
                folders[0].join(".agents/skills"),
                folders[0].join(".gemini/skills"),
                folders[0].join(".agent/skills"),
                folders[1].join(".agents/skills"),
                folders[1].join(".gemini/skills"),
                folders[1].join(".agent/skills"),
            ]
        );
    }
}
