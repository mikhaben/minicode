use minicode_app_client::rules::accounts::harness_title_text;
use minicode_app_client::rules::catalog::{PickerKind, merge_catalog};
use minicode_app_client::rules::mcp::{
    McpServerStatus, is_project_mcp, mcp_server_key, mcp_server_status,
};
use minicode_app_client::rules::skill_list::{skill_groups, skill_harnesses};
use minicode_protocol::HarnessId;
use minicode_protocol::context::{McpServers, SkillList};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorRow {
    pub key: String,
    pub name: String,
    pub provider: String,
    pub detail: String,
    pub status: McpServerStatus,
}

pub fn connector_rows(value: &McpServers) -> Vec<ConnectorRow> {
    engine_connector_rows(value, None)
}

pub fn engine_connector_rows(value: &McpServers, engine: Option<&HarnessId>) -> Vec<ConnectorRow> {
    value
        .servers
        .iter()
        .filter(|server| !is_project_mcp(&server.connection))
        .filter(|server| engine.is_none_or(|engine| server.connection.provider == *engine))
        .map(|server| {
            let connection = &server.connection;
            ConnectorRow {
                key: mcp_server_key(connection),
                name: connection.name.clone(),
                provider: connection.provider.to_string(),
                detail: if engine.is_some() {
                    connection.transport.clone()
                } else {
                    format!(
                        "{} · {}",
                        harness_title_text(connection.provider.as_str()),
                        connection.transport
                    )
                },
                status: mcp_server_status(server, value),
            }
        })
        .collect()
}

pub fn connector_mark<'r>(row: &'r ConnectorRow, engine: Option<&HarnessId>) -> Option<&'r str> {
    engine.is_none().then_some(row.provider.as_str())
}

pub fn connectors_health_note(value: &McpServers) -> Option<String> {
    value
        .health_error
        .as_ref()
        .map(|error| format!("Couldn’t check Claude Code’s servers: {error}"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillRow {
    pub path: String,
    pub name: String,
    pub description: String,
    pub harnesses: String,
}

pub fn skill_rows(list: &SkillList) -> Vec<SkillRow> {
    engine_skill_rows(list, None)
}

pub fn engine_skill_rows(list: &SkillList, engine: Option<&HarnessId>) -> Vec<SkillRow> {
    let selected;
    let list = if let Some(engine) = engine {
        selected = SkillList {
            skills: list
                .skills
                .iter()
                .filter(|skill| skill.harnesses.contains(engine))
                .cloned()
                .collect(),
            ..list.clone()
        };
        &selected
    } else {
        list
    };
    let catalog = merge_catalog(list);
    skill_groups(&catalog.skills)
        .into_iter()
        .find(|group| group.scope.as_str() == "user")
        .map(|group| group.skills)
        .unwrap_or_default()
        .into_iter()
        .map(|skill| SkillRow {
            path: match &skill.kind {
                PickerKind::File { path, .. } => path.clone(),
                _ => String::new(),
            },
            name: skill.name.clone(),
            description: skill.description.clone(),
            harnesses: if engine.is_some() {
                String::new()
            } else {
                skill_harnesses(skill)
                    .iter()
                    .map(|harness| harness_title_text(harness.as_str()))
                    .collect::<Vec<_>>()
                    .join(" · ")
            },
        })
        .collect()
}

pub fn skills_cut_short(list: &SkillList) -> Option<String> {
    list.truncated.then(|| {
        format!(
            "Showing the first {} skills",
            list.max_skills.unwrap_or(list.skills.len() as u64)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn servers() -> McpServers {
        serde_json::from_value(serde_json::json!({"servers": [
            {"provider": "claude", "name": "github", "scope": "user", "configPath": "/synthetic/.mcp.json", "transport": "stdio", "enabled": true},
            {"provider": "codex", "name": "reference", "scope": "user", "configPath": "/synthetic/config.toml", "transport": "http", "enabled": true}
        ]}))
        .expect("synthetic connectors")
    }

    fn skills() -> SkillList {
        serde_json::from_value(serde_json::json!({"truncated": false, "skills": [
            {"name": "review", "description": "Review a change", "path": "/synthetic/review/SKILL.md", "scope": "user", "harnesses": ["codex", "pi"]},
            {"name": "test", "description": "Run tests", "path": "/synthetic/test/SKILL.md", "scope": "user", "harnesses": ["claude", "opencode"]}
        ]}))
        .expect("synthetic skills")
    }

    #[test]
    fn a_known_engine_lists_only_its_own_connectors_without_a_mark() {
        let engine = HarnessId::new("codex");
        let rows = engine_connector_rows(&servers(), Some(&engine));
        assert_eq!(
            rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            ["reference"]
        );
        assert_eq!(connector_mark(&rows[0], Some(&engine)), None);
        assert_eq!(rows[0].detail, "http");
        let every = engine_connector_rows(&servers(), None);
        assert_eq!(every.len(), 2, "an unknown engine keeps every row");
        assert_eq!(connector_mark(&every[0], None), Some("claude"));
        assert_eq!(every[0].detail, "Claude Code · stdio");
    }

    #[test]
    fn selecting_the_engine_skill_before_merging_names() {
        let list: SkillList = serde_json::from_value(serde_json::json!({
            "truncated": false, "skills": [
                {"name": "shared", "description": "Claude copy", "path": "/synthetic/claude/shared/SKILL.md", "scope": "user", "harnesses": ["claude"]},
                {"name": "shared", "description": "Pi copy", "path": "/synthetic/pi/shared/SKILL.md", "scope": "user", "harnesses": ["pi"]}
            ]
        })).expect("synthetic same-name skills");
        assert_eq!(
            engine_skill_rows(&list, Some(&HarnessId::new("pi"))),
            vec![SkillRow {
                path: "/synthetic/pi/shared/SKILL.md".into(),
                name: "shared".into(),
                description: "Pi copy".into(),
                harnesses: String::new(),
            }]
        );
    }

    #[test]
    fn a_known_engine_lists_only_its_own_skills_without_harness_labels() {
        let engine = HarnessId::new("claude");
        let rows = engine_skill_rows(&skills(), Some(&engine));
        assert_eq!(
            rows.iter()
                .map(|row| (row.name.as_str(), row.harnesses.as_str()))
                .collect::<Vec<_>>(),
            [("test", "")]
        );
        let every = engine_skill_rows(&skills(), None);
        assert_eq!(
            every
                .iter()
                .map(|row| row.harnesses.as_str())
                .collect::<Vec<_>>(),
            ["Codex · Pi", "Claude Code · OpenCode"]
        );
    }
}
