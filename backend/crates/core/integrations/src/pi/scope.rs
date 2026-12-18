use std::cmp::Ordering;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::ACCOUNT_FOLDER;
use super::glob::Glob;
use super::protocol::THINKING_LEVELS;
use minicode_harness::api::ModelInfo;
use minicode_kernel::EnvMap;

const PROJECT_DIR: &str = ".pi";

pub(super) fn enabled_models(env: &EnvMap, cwd: &Path) -> Option<Vec<String>> {
    let agent_dir = agent_dir(env)?;
    let global = read_json(&agent_dir.join("settings.json"));
    let project_file = cwd.join(PROJECT_DIR).join("settings.json");
    let project = if project_file.exists() && project_trusted(&agent_dir, global.as_ref(), cwd) {
        read_json(&project_file)
    } else {
        None
    };
    let value = [project.as_ref(), global.as_ref()]
        .into_iter()
        .flatten()
        .find_map(|settings| settings.get("enabledModels"))?;
    let patterns = value.as_array()?;
    Some(
        patterns
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    )
}

fn agent_dir(env: &EnvMap) -> Option<PathBuf> {
    let home = env
        .0
        .get(OsStr::new("HOME"))
        .filter(|home| !home.is_empty())
        .map(PathBuf::from);
    match home {
        Some(home) => Some(ACCOUNT_FOLDER.resolve(env, &home)),
        None => ACCOUNT_FOLDER.named(env, Path::new("/")),
    }
}

fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    value.is_object().then_some(value)
}

fn project_trusted(agent_dir: &Path, global: Option<&Value>, cwd: &Path) -> bool {
    let decisions = read_json(&agent_dir.join("trust.json"));
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_owned());
    let nearest = decisions.as_ref().and_then(|decisions| {
        cwd.ancestors()
            .find_map(|folder| decisions.get(folder.to_str()?).and_then(Value::as_bool))
    });
    nearest.unwrap_or_else(|| {
        global
            .and_then(|settings| settings.get("defaultProjectTrust"))
            .and_then(Value::as_str)
            == Some("always")
    })
}

struct Candidate<'a> {
    provider: &'a str,
    id: &'a str,
    name: &'a str,
}

pub(super) fn scope_list(
    env: &EnvMap,
    cwd: &Path,
    models: &mut Vec<minicode_protocol::sessions::AgentModel>,
) {
    let Some(patterns) = enabled_models(env, cwd) else {
        return;
    };
    let candidates: Vec<_> = models
        .iter()
        .map(|model| {
            let provider = model.provider.as_ref().map_or("", |p| p.id.as_str());
            let id = model.native_id.as_deref().unwrap_or(&model.id);
            Candidate {
                provider,
                id: id
                    .strip_prefix(provider)
                    .and_then(|rest| rest.strip_prefix('/'))
                    .unwrap_or(id),
                name: &model.name,
            }
        })
        .collect();
    let selected = scope(&patterns, &candidates);
    if selected.iter().any(|selected| *selected) {
        let mut selected = selected.into_iter();
        models.retain(|_| selected.next().unwrap_or(false));
    }
}

pub(super) fn hide_unscoped(patterns: &[String], models: &mut [ModelInfo]) {
    let candidates: Vec<Candidate<'_>> = models
        .iter()
        .map(|model| {
            let provider = model.provider.as_ref().map_or("", |p| p.id.as_str());
            Candidate {
                provider,
                id: model
                    .id
                    .strip_prefix(provider)
                    .and_then(|rest| rest.strip_prefix('/'))
                    .unwrap_or(&model.id),
                name: &model.name,
            }
        })
        .collect();
    let scoped = scope(patterns, &candidates);
    if scoped.iter().any(|selected| *selected) {
        for (model, selected) in models.iter_mut().zip(scoped) {
            model.hidden = !selected;
        }
    }
}

fn scope(patterns: &[String], models: &[Candidate<'_>]) -> Vec<bool> {
    let mut selected = vec![false; models.len()];
    for pattern in patterns {
        if pattern.contains(['*', '?', '[']) {
            let glob_pattern = strip_thinking(pattern);
            if let Some(exact) = find_exact(glob_pattern, models) {
                selected[exact] = true;
                continue;
            }
            let glob = match Glob::new(glob_pattern) {
                Ok(glob) => glob,
                Err(unsupported) => {
                    tracing::warn!(
                        event = "harness.pi.model_pattern",
                        feature = unsupported.0,
                        "Pi enabledModels pattern {pattern} uses a glob feature Minicode doesn't match; it selects nothing"
                    );
                    continue;
                }
            };
            for (index, model) in models.iter().enumerate() {
                let full = format!("{}/{}", model.provider, model.id);
                if glob.matches(&full) || glob.matches(model.id) {
                    selected[index] = true;
                }
            }
            continue;
        }
        if let Some(hit) = parse_pattern(pattern, models) {
            selected[hit] = true;
        }
    }
    selected
}

fn strip_thinking(pattern: &str) -> &str {
    match pattern.rsplit_once(':') {
        Some((glob, level)) if THINKING_LEVELS.contains(&level) => glob,
        _ => pattern,
    }
}

fn parse_pattern(pattern: &str, models: &[Candidate<'_>]) -> Option<usize> {
    try_match(pattern, models).or_else(|| {
        let (prefix, _) = pattern.rsplit_once(':')?;
        parse_pattern(prefix, models)
    })
}

fn find_exact(reference: &str, models: &[Candidate<'_>]) -> Option<usize> {
    let trimmed = reference.trim();
    if trimmed.is_empty() {
        return None;
    }
    let wanted = trimmed.to_lowercase();
    let only = |hits: Vec<usize>| -> Result<Option<usize>, ()> {
        match hits.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(*one)),
            _ => Err(()),
        }
    };
    let canonical = indices(models, |m| {
        format!("{}/{}", m.provider, m.id).to_lowercase() == wanted
    });
    match only(canonical) {
        Ok(Some(hit)) => return Some(hit),
        Err(()) => return None,
        Ok(None) => {}
    }
    if let Some((provider, id)) = trimmed.split_once('/') {
        let (provider, id) = (provider.trim().to_lowercase(), id.trim().to_lowercase());
        if !provider.is_empty() && !id.is_empty() {
            let split = indices(models, |m| {
                m.provider.to_lowercase() == provider && m.id.to_lowercase() == id
            });
            match only(split) {
                Ok(Some(hit)) => return Some(hit),
                Err(()) => return None,
                Ok(None) => {}
            }
        }
    }
    only(indices(models, |m| m.id.to_lowercase() == wanted))
        .ok()
        .flatten()
}

fn try_match(pattern: &str, models: &[Candidate<'_>]) -> Option<usize> {
    if let Some(exact) = find_exact(pattern, models) {
        return Some(exact);
    }
    let wanted = pattern.to_lowercase();
    let hits = indices(models, |m| {
        m.id.to_lowercase().contains(&wanted) || m.name.to_lowercase().contains(&wanted)
    });
    let (aliases, dated): (Vec<usize>, Vec<usize>) =
        hits.into_iter().partition(|hit| is_alias(models[*hit].id));
    let mut pool = if aliases.is_empty() { dated } else { aliases };
    pool.sort_by(|a, b| locale_compare(models[*b].id, models[*a].id));
    pool.first().copied()
}

fn indices(models: &[Candidate<'_>], keep: impl Fn(&Candidate<'_>) -> bool) -> Vec<usize> {
    models
        .iter()
        .enumerate()
        .filter(|(_, model)| keep(model))
        .map(|(index, _)| index)
        .collect()
}

fn is_alias(id: &str) -> bool {
    if id.ends_with("-latest") {
        return true;
    }
    let bytes = id.as_bytes();
    let dated = bytes.len() >= 9
        && bytes[bytes.len() - 9] == b'-'
        && bytes[bytes.len() - 8..].iter().all(u8::is_ascii_digit);
    !dated
}

fn locale_compare(a: &str, b: &str) -> Ordering {
    let primary = |c: char| {
        let rank = if c.is_alphabetic() {
            2
        } else if c.is_numeric() {
            1
        } else {
            0
        };
        (rank, c.to_lowercase().next().unwrap_or(c))
    };
    a.chars()
        .map(primary)
        .cmp(b.chars().map(primary))
        .then_with(|| {
            a.chars()
                .map(char::is_uppercase)
                .cmp(b.chars().map(char::is_uppercase))
        })
}

#[cfg(test)]
mod tests {
    use minicode_protocol::sessions::ModelProvider;

    use super::*;
    use crate::test_helpers::env_of as env;

    fn model(provider: &str, id: &str, name: &str) -> ModelInfo {
        ModelInfo {
            id: format!("{provider}/{id}"),
            name: name.into(),
            description: None,
            provider: Some(ModelProvider {
                id: provider.into(),
                name: provider.into(),
            }),
            hidden: false,
            default: false,
            context_window: None,
            settings: Vec::new(),
        }
    }

    fn catalog() -> Vec<ModelInfo> {
        vec![
            model("openai-codex", "gpt-6-luna", "GPT-6 Luna"),
            model("openai-codex", "gpt-6-astra", "GPT-6 Astra"),
            model("opencode", "gpt-6-luna", "GPT-6 Luna"),
            model("openrouter", "openai/gpt-6-luna", "OpenAI: GPT-6 Luna"),
            model(
                "openrouter",
                "moonshotai/kimi-k2.6",
                "MoonshotAI: Kimi K2.6",
            ),
            model(
                "anthropic",
                "claude-sonnet-4-5-20250929",
                "Claude Sonnet 4.5",
            ),
            model("anthropic", "claude-sonnet-4-5", "Claude Sonnet 4.5"),
            model("anthropic", "claude-sonnet-4-20250514", "Claude Sonnet 4"),
            model("vercel-ai-gateway", "zai/glm-5.1", "GLM 5.1"),
        ]
    }

    fn shown(patterns: &[&str]) -> Vec<String> {
        let mut models = catalog();
        let patterns: Vec<String> = patterns.iter().map(|p| (*p).to_owned()).collect();
        hide_unscoped(&patterns, &mut models);
        models
            .into_iter()
            .filter(|model| !model.hidden)
            .map(|model| model.id)
            .collect()
    }

    #[test]
    fn patterns_select_what_pi_scopes_to() {
        let cases: [(&[&str], &[&str]); 15] = [
            (
                &["openai-codex/*"],
                &["openai-codex/gpt-6-luna", "openai-codex/gpt-6-astra"],
            ),
            (&["openrouter/*"], ALL),
            (
                &["openrouter/**"],
                &[
                    "openrouter/openai/gpt-6-luna",
                    "openrouter/moonshotai/kimi-k2.6",
                ],
            ),
            (
                &["*luna*"],
                &["openai-codex/gpt-6-luna", "opencode/gpt-6-luna"],
            ),
            (&["openai-codex/gpt-6-astra"], &["openai-codex/gpt-6-astra"]),
            (
                &["OPENAI-CODEX/GPT-6-ASTRA:high"],
                &["openai-codex/gpt-6-astra"],
            ),
            (&["gpt-6-luna"], &["openrouter/openai/gpt-6-luna"]),
            (&["luna"], &["openrouter/openai/gpt-6-luna"]),
            (&["sonnet"], &["anthropic/claude-sonnet-4-5"]),
            (&["sonnet-4-2025"], &["anthropic/claude-sonnet-4-20250514"]),
            (&["openai/gpt-6-luna"], &["openrouter/openai/gpt-6-luna"]),
            (&["glm:bogus"], &["vercel-ai-gateway/zai/glm-5.1"]),
            (
                &["anthropic/*:xhigh", "astra"],
                &[
                    "openai-codex/gpt-6-astra",
                    "anthropic/claude-sonnet-4-5-20250929",
                    "anthropic/claude-sonnet-4-5",
                    "anthropic/claude-sonnet-4-20250514",
                ],
            ),
            (&["nothing-like-this", "zzz/*"], ALL),
            (&[], ALL),
        ];
        for (patterns, expected) in cases {
            assert_eq!(shown(patterns), expected, "{patterns:?}");
        }
    }

    const ALL: &[&str] = &[
        "openai-codex/gpt-6-luna",
        "openai-codex/gpt-6-astra",
        "opencode/gpt-6-luna",
        "openrouter/openai/gpt-6-luna",
        "openrouter/moonshotai/kimi-k2.6",
        "anthropic/claude-sonnet-4-5-20250929",
        "anthropic/claude-sonnet-4-5",
        "anthropic/claude-sonnet-4-20250514",
        "vercel-ai-gateway/zai/glm-5.1",
    ];

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn settings_come_from_the_agent_folder_and_a_trusted_project() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let agent = root.path().join("accounts/pi");
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let env = env(&[("HOME", &home), ("PI_CODING_AGENT_DIR", &agent)]);

        assert_eq!(enabled_models(&env, &project), None);
        write(
            &home.join(".pi/agent/settings.json"),
            r#"{"enabledModels": ["home/*"]}"#,
        );
        assert_eq!(enabled_models(&env, &project), None);

        write(
            &agent.join("settings.json"),
            "\u{feff}{\"enabledModels\": [\"openai-codex/*\", 7, \"sonnet:high\"]}",
        );
        assert_eq!(
            enabled_models(&env, &project),
            Some(vec!["openai-codex/*".to_owned(), "sonnet:high".to_owned()])
        );

        write(
            &project.join(".pi/settings.json"),
            r#"{"enabledModels": ["luna"]}"#,
        );
        assert_eq!(
            enabled_models(&env, &project),
            Some(vec!["openai-codex/*".to_owned(), "sonnet:high".to_owned()]),
            "an untrusted project"
        );

        let canonical = std::fs::canonicalize(root.path()).unwrap();
        write(
            &agent.join("trust.json"),
            &serde_json::json!({ canonical.to_str().unwrap(): true }).to_string(),
        );
        assert_eq!(
            enabled_models(&env, &project),
            Some(vec!["luna".to_owned()])
        );

        write(
            &agent.join("trust.json"),
            &serde_json::json!({
                canonical.to_str().unwrap(): true,
                canonical.join("project").to_str().unwrap(): false,
            })
            .to_string(),
        );
        assert_eq!(
            enabled_models(&env, &project),
            Some(vec!["openai-codex/*".to_owned(), "sonnet:high".to_owned()]),
            "the nearest decision wins"
        );
    }

    #[test]
    fn default_trust_and_a_cleared_list() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let project = root.path().join("project");
        write(
            &project.join(".pi/settings.json"),
            r#"{"enabledModels": null}"#,
        );
        let env = env(&[("HOME", &home)]);
        let global = home.join(".pi/agent/settings.json");

        write(&global, r#"{"enabledModels": ["luna"]}"#);
        assert_eq!(
            enabled_models(&env, &project),
            Some(vec!["luna".to_owned()])
        );
        write(
            &global,
            r#"{"enabledModels": ["luna"], "defaultProjectTrust": "always"}"#,
        );
        assert_eq!(enabled_models(&env, &project), None);
    }

    #[test]
    fn ids_order_as_node_locale_compare() {
        for (a, b, expected) in [
            ("gpt-6-luna", "gpt-6.1-luna", Ordering::Less),
            ("gpt-6_x", "gpt-60", Ordering::Less),
            ("claude-sonnet-4", "claude-sonnet-4-5", Ordering::Less),
            ("a", "B", Ordering::Less),
            ("b", "B", Ordering::Less),
            ("model-9", "model-a", Ordering::Less),
        ] {
            assert_eq!(locale_compare(a, b), expected, "{a} vs {b}");
        }
    }
}
