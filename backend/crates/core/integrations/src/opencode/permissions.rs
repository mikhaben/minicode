use std::collections::HashSet;

use serde_json::{Value, json};

use minicode_protocol::sessions::RuntimeMode;

pub(crate) fn v2_rules(
    mode: RuntimeMode,
    agent: &str,
    agents: &[Value],
    disable_builtin_subagents: bool,
) -> Vec<Value> {
    let rule =
        |action: &str, effect: &str| json!({"action": action, "resource": "*", "effect": effect});
    let mut rules = if mode == RuntimeMode::FullAccess {
        vec![rule("*", "allow")]
    } else {
        let edit = if matches!(mode, RuntimeMode::Supervised | RuntimeMode::Unknown) {
            "ask"
        } else {
            "allow"
        };
        vec![
            rule("shell", "ask"),
            rule("edit", edit),
            rule("external_directory", "ask"),
        ]
    };
    for listed in agents {
        let id = listed.get("id").and_then(Value::as_str);
        if id != Some(agent) {
            continue;
        }
        let Some(own) = listed.get("permissions").and_then(Value::as_array) else {
            continue;
        };
        let mut denied = HashSet::new();
        for allowed in own {
            let field = |key: &str| allowed.get(key).and_then(Value::as_str);
            if field("effect") == Some("deny")
                && field("resource") == Some("*")
                && let Some(action) = field("action")
            {
                denied.insert(action);
            }
            if field("effect") == Some("deny")
                || field("action").is_some_and(|action| denied.contains(action))
                || (mode != RuntimeMode::FullAccess
                    && field("effect") == Some("allow")
                    && field("resource").is_some_and(|resource| resource != "*")
                    && matches!(field("action"), Some("edit" | "external_directory")))
            {
                rules.push(allowed.clone());
            }
        }
    }
    if disable_builtin_subagents {
        rules.push(rule("subagent", "deny"));
    }
    rules
}

pub(crate) fn automatic(mode: RuntimeMode) -> Option<&'static str> {
    (mode == RuntimeMode::FullAccess).then_some("once")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_access_preserves_whole_tool_denies_and_the_subagent_toggle() {
        let agents = vec![
            json!({"id":"build","permissions":[
                {"action":"*","resource":"*","effect":"allow"},
                {"action":"read","resource":"*","effect":"deny"},
                {"action":"shell","resource":"dangerous *","effect":"deny"}
            ]}),
            json!({"id":"other","permissions":[
                {"action":"edit","resource":"*","effect":"deny"}
            ]}),
        ];
        for off in [false, true] {
            let mut expected = vec![
                json!({"action":"*","resource":"*","effect":"allow"}),
                json!({"action":"read","resource":"*","effect":"deny"}),
                json!({"action":"shell","resource":"dangerous *","effect":"deny"}),
            ];
            if off {
                expected.push(json!({"action":"subagent","resource":"*","effect":"deny"}));
            }
            assert_eq!(
                v2_rules(RuntimeMode::FullAccess, "build", &agents, off),
                expected
            );
        }
    }

    #[test]
    fn the_agents_path_denies_follow_every_modes_wildcard() {
        let own = vec![
            json!({"action":"edit","resource":"secrets/*","effect":"deny"}),
            json!({"action":"shell","resource":"rm -rf *","effect":"deny"}),
        ];
        let agents = vec![json!({"id":"build","permissions":own})];
        for mode in [
            RuntimeMode::Supervised,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
            RuntimeMode::FullAccess,
        ] {
            let rules = v2_rules(mode, "build", &agents, false);
            assert_eq!(rules[rules.len() - 2..], own[..], "{mode:?}");
        }
    }

    #[test]
    fn deny_then_allow_exceptions_keep_their_order_in_every_mode() {
        let suffix = vec![
            json!({"action":"edit","resource":"*","effect":"deny"}),
            json!({"action":"bash","resource":"*","effect":"deny"}),
            json!({"action":"edit","resource":"packages/web/src/content/docs/*.mdx","effect":"allow"}),
            json!({"action":"bash","resource":"git *","effect":"allow"}),
        ];
        let agents = vec![json!({"id":"build","permissions":suffix})];
        for mode in [RuntimeMode::FullAccess, RuntimeMode::Supervised] {
            let mut expected = if mode == RuntimeMode::FullAccess {
                vec![json!({"action":"*","resource":"*","effect":"allow"})]
            } else {
                vec![
                    json!({"action":"shell","resource":"*","effect":"ask"}),
                    json!({"action":"edit","resource":"*","effect":"ask"}),
                    json!({"action":"external_directory","resource":"*","effect":"ask"}),
                ]
            };
            expected.extend(suffix.clone());
            assert_eq!(
                v2_rules(mode, "build", &agents, false),
                expected,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn v2_rules_keep_only_the_agents_path_allowances() {
        let agents = vec![
            json!({"id": "build", "permissions": [
                {"action": "edit", "resource": "/build/*", "effect": "allow"},
                {"action": "shell", "resource": "*", "effect": "allow"},
                {"action": "edit", "resource": "*", "effect": "allow"}
            ]}),
            json!({"id": "other", "permissions": [
                {"action": "edit", "resource": "/other/*", "effect": "allow"}
            ]}),
        ];
        assert_eq!(
            v2_rules(RuntimeMode::FullAccess, "build", &agents, false),
            vec![json!({"action": "*", "resource": "*", "effect": "allow"})]
        );
        assert_eq!(
            v2_rules(RuntimeMode::Supervised, "build", &agents, false),
            vec![
                json!({"action": "shell", "resource": "*", "effect": "ask"}),
                json!({"action": "edit", "resource": "*", "effect": "ask"}),
                json!({"action": "external_directory", "resource": "*", "effect": "ask"}),
                json!({"action": "edit", "resource": "/build/*", "effect": "allow"}),
            ]
        );
        assert_eq!(
            v2_rules(RuntimeMode::Auto, "build", &[], false)[1],
            json!({"action": "edit", "resource": "*", "effect": "allow"})
        );
    }

    #[test]
    fn only_the_users_choice_answers_by_itself() {
        assert_eq!(automatic(RuntimeMode::FullAccess), Some("once"));
        for mode in [
            RuntimeMode::Supervised,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
        ] {
            assert_eq!(automatic(mode), None, "{mode:?}");
        }
    }
}
