use super::blank::is_blank_session;
use super::json_text::{balanced_object, limit_section};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{Block, Session};

const BRANCH_PROMPT_MESSAGE_CHARS: usize = 8_000;

const BRANCH_FRAGMENT_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedWorktree {
    pub path: String,
    pub branch: Option<String>,
}

pub fn session_work_cwd(session: &Session) -> &str {
    session
        .worktree_cwd
        .as_deref()
        .filter(|cwd| !cwd.is_empty())
        .unwrap_or(&session.cwd)
}

pub fn is_auto_worktree_branch(branch: &str) -> bool {
    branch.strip_prefix("mc/").is_some_and(|rest| {
        rest.len() == 8
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

pub fn named_worktree_branch(fragment: &str) -> Option<String> {
    let fragment = fragment.trim();
    let clean = fragment
        .strip_prefix("mc/")
        .unwrap_or(fragment)
        .trim_matches('/');
    (!clean.is_empty()).then(|| format!("mc/{clean}"))
}

pub fn fresh_session(source: &Session, id: String, cwd: &str) -> Session {
    Session {
        id,
        harness: source.harness,
        model: source.model.clone(),
        model_settings: source.model_settings.clone(),
        runtime_mode: source.runtime_mode,
        title: source.harness.as_str().to_owned(),
        cwd: cwd.to_owned(),
        busy: false,
        background_tasks: Vec::new(),
        background_agents: 0,
        native_agents: Vec::new(),
        provider_retry: None,
        pending_agent_messages: Vec::new(),
        queued_messages: Vec::new(),
        sending: Vec::new(),
        queue_status: None,
        queue_pause: None,
        uncertain_queue_ids: Vec::new(),
        editing_queued_message_id: None,
        usage_limit: None,
        provider_session_id: None,
        provider_transcript: None,
        handoff: None,
        context: None,
        linked_work_item: None,
        pending_question: None,
        branch: None,
        worktree_cwd: None,
        workspace_mode: None,
        worktree_base: None,
        worktree_removed: false,
        automation_id: None,
        parent_session_id: None,
        inbox_ask: None,
        blocks: Vec::new(),
        fallback_disabled: false,
        fallback_models: Vec::new(),
    }
}

pub fn session_in_worktree(
    session: &Session,
    tree: &SelectedWorktree,
    fresh_id: String,
) -> Session {
    if !session.worktree_removed && session_work_cwd(session) == tree.path {
        return session.clone();
    }
    let mut target = if session.worktree_removed || is_blank_session(session) {
        session.clone()
    } else {
        fresh_session(session, fresh_id, &session.cwd)
    };
    target.worktree_removed = false;
    target.worktree_cwd = (tree.path != session.cwd).then(|| tree.path.clone());
    target.branch.clone_from(&tree.branch);
    target.provider_session_id = None;
    target.provider_transcript = None;
    if let Some(handoff) = target.handoff.as_mut() {
        handoff.conversation = None;
    }
    target.context = None;
    target
}

pub fn has_sent_message(session: &Session) -> bool {
    session
        .blocks
        .iter()
        .any(|block| matches!(&**block, Block::User(user) if !user.draft))
}

pub fn branch_namer(namers: &[HarnessId], preferred: HarnessId) -> Option<HarnessId> {
    if namers.contains(&preferred) {
        return Some(preferred);
    }
    namers.first().copied()
}

pub fn build_branch_name_prompt(message: &str) -> String {
    let quoted = limit_section(message, BRANCH_PROMPT_MESSAGE_CHARS);
    [
        "You generate concise git branch names.",
        "Return a JSON object with key: branch.",
        "Do not call tools. Reply with JSON only.",
        "Rules:",
        "- Branch should describe the requested work from the user message.",
        "- Keep it short and specific (2-6 words).",
        "- Use plain words only, no issue prefixes and no punctuation-heavy text.",
        "",
        "User message:",
        &quoted,
    ]
    .join("\n")
}

pub fn parse_branch_name(raw: &str) -> Option<String> {
    let named = json_branch(raw);
    let fragment = sanitize_branch_fragment(named.as_deref().unwrap_or(raw));
    (!fragment.is_empty()).then_some(fragment)
}

pub fn configured_branch_prompt(
    message: &str,
    settings: &minicode_protocol::settings::Settings,
) -> String {
    use minicode_protocol::settings::BranchNamingMode;
    let rule = match settings.worktrees_branch_naming_mode {
        BranchNamingMode::Static => {
            "Return only the descriptive branch fragment. The application adds its configured prefix."
        }
        BranchNamingMode::Semantic => {
            "Return a complete lowercase branch name with a semantic prefix such as feat/add-search, fix/login-timeout, refactor/auth, docs/setup or chore/update-deps."
        }
        BranchNamingMode::Custom => {
            "Return the complete valid Git branch name exactly as instructed. No prefix or suffix will be added."
        }
        BranchNamingMode::Unknown => "Return only the descriptive branch fragment.",
    };
    let custom = if settings.worktrees_branch_naming_mode == BranchNamingMode::Custom {
        settings.worktrees_branch_instructions.as_str()
    } else {
        ""
    };
    let message = limit_section(message, BRANCH_PROMPT_MESSAGE_CHARS);
    format!(
        "You generate concise valid Git branch names.\nReturn a JSON object with key: branch.\nDo not call tools. Reply with JSON only.\n{rule}\nUser message:\n{message}\n{custom}"
    )
}

pub fn configured_branch_name(
    raw: &str,
    settings: &minicode_protocol::settings::Settings,
) -> Option<String> {
    use minicode_protocol::settings::BranchNamingMode;
    match settings.worktrees_branch_naming_mode {
        BranchNamingMode::Custom => {
            let name = json_branch(raw).unwrap_or_else(|| raw.trim().to_owned());
            (!name.trim().is_empty()).then(|| name.trim().to_owned())
        }
        BranchNamingMode::Semantic => parse_branch_name(raw),
        BranchNamingMode::Static => {
            let fragment = parse_branch_name(raw)?;
            let fragment = fragment.strip_prefix("mc/").unwrap_or(&fragment);
            let prefix = settings.worktrees_branch_prefix.trim_end_matches('/');
            Some(if prefix.is_empty() {
                fragment.to_owned()
            } else {
                format!("{prefix}/{fragment}")
            })
        }
        BranchNamingMode::Unknown => None,
    }
}

fn json_branch(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let mut fallback = None;
    let mut from = 0;
    while let Some(start) = trimmed[from..].find('{').map(|at| at + from) {
        let Some(object) = balanced_object(&trimmed[start..]) else {
            break;
        };
        from = start + 1;
        let Ok(serde_json::Value::Object(record)) = serde_json::from_str(object) else {
            continue;
        };
        if let Some(serde_json::Value::String(branch)) = record.get("branch") {
            return Some(branch.clone());
        }
        fallback.get_or_insert(String::new());
    }
    fallback
}

fn sanitize_branch_fragment(raw: &str) -> String {
    let edge = |c: char| matches!(c, '.' | '/' | '_' | '-') || c.is_whitespace();
    let lowered: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '`'))
        .collect();
    let normalized = lowered.trim_matches(edge);
    let mut fragment = String::new();
    for c in normalized.chars() {
        let kept = if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '/' | '_' | '-') {
            c
        } else {
            '-'
        };
        let repeated = matches!(kept, '/' | '-') && fragment.ends_with(kept);
        if !repeated {
            fragment.push(kept);
        }
    }
    let trimmed = fragment.trim_matches(['.', '/', '_', '-']);
    let cut: String = trimmed.chars().take(BRANCH_FRAGMENT_CHARS).collect();
    cut.trim_end_matches(['.', '/', '_', '-']).to_owned()
}

#[cfg(test)]
mod configured_tests {
    use super::*;
    use minicode_protocol::settings::{BranchNamingMode, Settings};

    #[test]
    fn configured_branch_names_preserve_custom_names_and_apply_only_the_selected_prefix() {
        let mut settings = Settings::default();
        assert_eq!(
            configured_branch_name(r#"{"branch":"Add Search"}"#, &settings).as_deref(),
            Some("mc/add-search")
        );
        settings.worktrees_branch_prefix = String::new();
        assert_eq!(
            configured_branch_name(r#"{"branch":"Add Search"}"#, &settings).as_deref(),
            Some("add-search")
        );
        settings.worktrees_branch_naming_mode = BranchNamingMode::Semantic;
        settings.worktrees_branch_prefix = "ignored".into();
        assert_eq!(
            configured_branch_name(r#"{"branch":"feat/Add Search"}"#, &settings).as_deref(),
            Some("feat/add-search")
        );
        settings.worktrees_branch_naming_mode = BranchNamingMode::Custom;
        assert_eq!(
            configured_branch_name(r#"{"branch":"MIKE/ENG-42-Add.Search"}"#, &settings).as_deref(),
            Some("MIKE/ENG-42-Add.Search")
        );
        assert!(configured_branch_name(r#"{"branch":""}"#, &settings).is_none());
    }

    #[test]
    fn custom_instructions_and_semantic_rules_reach_the_naming_prompt() {
        let mut settings = Settings {
            worktrees_branch_naming_mode: BranchNamingMode::Semantic,
            ..Settings::default()
        };
        assert!(configured_branch_prompt("Add search", &settings).contains("feat/add-search"));
        settings.worktrees_branch_naming_mode = BranchNamingMode::Custom;
        settings.worktrees_branch_instructions = "Use ENG-42 and keep uppercase".into();
        let prompt = configured_branch_prompt("Add search", &settings);
        assert!(prompt.contains("Use ENG-42 and keep uppercase"));
        assert!(prompt.contains("No prefix or suffix"));
        assert!(prompt.contains("Add search"));
    }
}

#[cfg(test)]
mod tests {
    use minicode_integrations::{claude, codex, opencode, pi};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use super::*;
    use minicode_protocol::sessions::{ContextUsage, RuntimeMode, UserBlock};

    fn session(blocks: Vec<Block>) -> Session {
        let mut session = fresh_session(
            &Session {
                id: "source".into(),
                harness: codex::ID,
                model: "codex:test".into(),
                model_settings: BTreeMap::from([("effort".into(), "high".into())]),
                runtime_mode: RuntimeMode::Supervised,
                ..fresh_session_base()
            },
            "s".into(),
            "/repo",
        );
        session.blocks = blocks.into_iter().map(Arc::new).collect();
        session
    }

    fn fresh_session_base() -> Session {
        Session {
            id: String::new(),
            title: "Codex".into(),
            ..crate::session::test_session(claude::ID, "", Vec::new())
        }
    }

    fn user(id: &str, text: &str, draft: bool) -> Block {
        Block::User(UserBlock {
            id: id.into(),
            text: text.into(),
            draft,
            ..UserBlock::default()
        })
    }

    fn tree(path: &str) -> SelectedWorktree {
        SelectedWorktree {
            path: path.into(),
            branch: Some("work".into()),
        }
    }

    #[test]
    fn a_selected_worktree_moves_blank_and_removed_conversations_and_forks_started_ones() {
        let blank = session(Vec::new());
        let moved = session_in_worktree(&blank, &tree("/wt"), "n".into());
        assert_eq!((moved.id.as_str(), moved.cwd.as_str()), ("s", "/repo"));
        assert_eq!(
            (moved.worktree_cwd.as_deref(), moved.branch.as_deref()),
            (Some("/wt"), Some("work"))
        );

        let mut started = session(vec![user("u", "Work", false)]);
        started.provider_session_id = Some("thread".into());
        let fork = session_in_worktree(&started, &tree("/wt"), "n".into());
        assert_eq!(fork.id, "n");
        assert!(fork.blocks.is_empty());
        assert_eq!(fork.model, "codex:test");
        assert_eq!(fork.model_settings, started.model_settings);
        assert_eq!(fork.provider_session_id, None);

        let mut removed = started.clone();
        removed.worktree_removed = true;
        removed.worktree_cwd = Some("/removed".into());
        removed.context = Some(ContextUsage {
            used: 42,
            window: None,
        });
        let kept = session_in_worktree(&removed, &tree("/wt"), "n".into());
        assert_eq!(kept.id, "s");
        assert_eq!(kept.blocks, removed.blocks);
        assert!(!kept.worktree_removed);
        assert_eq!((kept.provider_session_id, kept.context), (None, None));

        let main = session_in_worktree(&blank, &tree("/repo"), "n".into());
        assert_eq!(main.worktree_cwd, None);

        let mut there = blank.clone();
        there.worktree_cwd = Some("/wt".into());
        there.provider_session_id = Some("kept".into());
        let same = session_in_worktree(&there, &tree("/wt"), "n".into());
        assert_eq!(same, there);
    }

    #[test]
    fn generated_branch_names_become_clean_automatic_branches() {
        assert_eq!(
            named_worktree_branch("pi-naming").as_deref(),
            Some("mc/pi-naming")
        );
        assert_eq!(
            named_worktree_branch(" mc//fix ").as_deref(),
            Some("mc/fix")
        );
        assert_eq!(named_worktree_branch("mc/"), None);
        assert_eq!(
            parse_branch_name("Sure: {\"branch\": \"Fix Login Bug!\"}").as_deref(),
            Some("fix-login-bug")
        );
        assert_eq!(
            parse_branch_name("{\"other\": 1} {\"branch\": \"a//b--c\"}").as_deref(),
            Some("a/b-c")
        );
        assert_eq!(parse_branch_name("{\"branch\": \"...\"}"), None);
        assert_eq!(
            parse_branch_name("  'Add tests.'  ").as_deref(),
            Some("add-tests")
        );
        assert_eq!(
            parse_branch_name(&"x".repeat(70)).map(|name| name.len()),
            Some(64)
        );
        assert!(is_auto_worktree_branch("mc/abcd1234"));
        for other in ["mc/ABCD1234", "mc/abc", "mc/abcd12345", "monocode/abcd1234"] {
            assert!(!is_auto_worktree_branch(other), "{other}");
        }
    }

    #[test]
    fn a_branch_namer_is_borrowed_when_the_session_cannot_name() {
        let all = [claude::ID, codex::ID, opencode::ID];
        assert_eq!(branch_namer(&all, codex::ID), Some(codex::ID));
        assert_eq!(branch_namer(&all, pi::ID), Some(claude::ID));
        assert_eq!(branch_namer(&[codex::ID], pi::ID), Some(codex::ID));
        assert_eq!(branch_namer(&[], claude::ID), None);
    }
}
