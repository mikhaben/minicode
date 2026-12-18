use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::protocol::{self, ApprovalKind, str_field};
use minicode_harness::api::HarnessEvent;
use minicode_harness::shared::files::inside_workspace;
use minicode_protocol::sessions::{RequestId, RuntimeMode};

pub(crate) const ELICITATION: &str = "mcpServer/elicitation/request";

pub(crate) const UNSUPPORTED_ELICITATION: &str = "This MCP server requested a form or browser sign-in that Minicode does not support yet. Complete it in the server's own interface.";

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Kind {
    Command,
    FileChange,
    Permissions { permissions: Value },
    Elicitation { content: Value },
}

pub(crate) struct Context<'a> {
    pub runtime_mode: RuntimeMode,
    pub text_run: bool,
    pub idle: bool,
    pub cwd: &'a Path,
    pub change_paths: &'a [PathBuf],
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Decision {
    Respond(Value),
    Ask {
        kind: Kind,
        event: Box<HarnessEvent>,
    },
    Notify {
        text: String,
        response: Value,
    },
}

pub(crate) fn decide(
    method: &str,
    params: &Value,
    request_id: &RequestId,
    ctx: &Context<'_>,
) -> Option<Decision> {
    if method == ELICITATION {
        return Some(elicitation(params, request_id, ctx));
    }
    let (wire_kind, event) = protocol::map_approval_request(method, params, request_id)?;
    let kind = match wire_kind {
        ApprovalKind::Command => Kind::Command,
        ApprovalKind::FileChange => Kind::FileChange,
        ApprovalKind::Permissions => Kind::Permissions {
            permissions: params
                .get("permissions")
                .cloned()
                .unwrap_or_else(|| json!({})),
        },
    };
    if ctx.text_run || ctx.idle {
        return Some(Decision::Respond(response(&kind, false)));
    }
    let full = ctx.runtime_mode == RuntimeMode::FullAccess;
    let automatic = match &kind {
        Kind::Permissions { permissions } => match ctx.runtime_mode {
            RuntimeMode::FullAccess | RuntimeMode::Auto => {
                Some(json!({"scope": "turn", "permissions": permissions}))
            }
            _ => None,
        },
        Kind::Command => full.then(|| response(&kind, true)),
        Kind::FileChange => {
            let grant_root = str_field(params, "grantRoot").map(Path::new);
            let edits = ctx.runtime_mode == RuntimeMode::AutoAcceptEdits
                && inside_workspace(ctx.change_paths, grant_root, ctx.cwd);
            (full || edits).then(|| response(&kind, true))
        }
        Kind::Elicitation { .. } => None,
    };
    Some(match automatic {
        Some(answer) => Decision::Respond(answer),
        None => Decision::Ask {
            kind,
            event: Box::new(event),
        },
    })
}

fn elicitation(params: &Value, request_id: &RequestId, ctx: &Context<'_>) -> Decision {
    let cancel = json!({"action": "cancel", "content": null, "_meta": null});
    if ctx.idle {
        return Decision::Respond(cancel);
    }
    let Some((title, content)) = confirmation(params) else {
        return Decision::Notify {
            text: UNSUPPORTED_ELICITATION.into(),
            response: cancel,
        };
    };
    let kind = Kind::Elicitation { content };
    if ctx.text_run {
        return Decision::Respond(response(&kind, false));
    }
    if ctx.runtime_mode == RuntimeMode::FullAccess {
        return Decision::Respond(response(&kind, true));
    }
    Decision::Ask {
        kind,
        event: Box::new(HarnessEvent::ApprovalRequested {
            request_id: request_id.clone(),
            title,
            kind: Some("other".into()),
            call_id: None,
            preview: None,
        }),
    }
}

pub(crate) fn response(kind: &Kind, allow: bool) -> Value {
    match (kind, allow) {
        (Kind::Command | Kind::FileChange, allow) => {
            json!({"decision": protocol::approval_decision(allow)})
        }
        (Kind::Permissions { permissions }, true) => {
            json!({"scope": "turn", "permissions": permissions})
        }
        (Kind::Permissions { .. }, false) => json!({"permissions": {}}),
        (Kind::Elicitation { content }, true) => {
            json!({"action": "accept", "content": content, "_meta": null})
        }
        (Kind::Elicitation { .. }, false) => {
            json!({"action": "decline", "content": null, "_meta": null})
        }
    }
}

pub(crate) fn confirmation(params: &Value) -> Option<(String, Value)> {
    const SCHEMA_KEYS: [&str; 7] = [
        "type",
        "properties",
        "required",
        "title",
        "description",
        "$schema",
        "additionalProperties",
    ];
    const FIELD_KEYS: [&str; 4] = ["type", "title", "description", "default"];
    let mode = params.get("mode").and_then(Value::as_str)?;
    if !["form", "openai/form", "openaiForm"].contains(&mode) {
        return None;
    }
    let schema = params.get("requestedSchema")?.as_object()?;
    let properties = schema.get("properties")?.as_object()?;
    if schema.get("type") != Some(&json!("object"))
        || schema
            .keys()
            .any(|key| !SCHEMA_KEYS.contains(&key.as_str()))
        || properties.len() > 1
    {
        return None;
    }
    let required = match schema.get("required") {
        None => &[][..],
        Some(required) => required.as_array()?.as_slice(),
    };
    if required
        .iter()
        .any(|key| key.as_str().is_none_or(|key| !properties.contains_key(key)))
    {
        return None;
    }
    let mut content = Map::new();
    let mut detail = None;
    if let Some((key, field)) = properties.iter().next() {
        let field = field.as_object()?;
        if field.get("type") != Some(&json!("boolean"))
            || field
                .keys()
                .any(|name| !FIELD_KEYS.contains(&name.as_str()))
        {
            return None;
        }
        let field = Value::Object(field.clone());
        let parts: Vec<&str> = [
            Some(str_field(&field, "title").unwrap_or(key)),
            str_field(&field, "description"),
        ]
        .into_iter()
        .flatten()
        .collect();
        detail = Some(parts.join(" — "));
        content.insert(key.clone(), Value::Bool(true));
    }
    let message = str_field(params, "message").unwrap_or("Approve request");
    let server = str_field(params, "serverName").unwrap_or("MCP");
    let title = match detail {
        Some(detail) if !detail.is_empty() => format!("{server}: {message} — {detail}"),
        _ => format!("{server}: {message}"),
    };
    Some((title, Value::Object(content)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(mode: RuntimeMode, cwd: &'a Path, paths: &'a [PathBuf]) -> Context<'a> {
        Context {
            runtime_mode: mode,
            text_run: false,
            idle: false,
            cwd,
            change_paths: paths,
        }
    }

    fn id() -> RequestId {
        RequestId("7".into())
    }

    fn asks(decision: Option<Decision>) -> bool {
        matches!(decision, Some(Decision::Ask { .. }))
    }

    const COMMAND: &str = "item/commandExecution/requestApproval";
    const FILE_CHANGE: &str = "item/fileChange/requestApproval";
    const PERMISSIONS: &str = "item/permissions/requestApproval";

    #[test]
    fn auto_accept_edits_answers_only_edits_inside_the_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cwd = dir.path().join("work");
        std::fs::create_dir(&cwd).expect("cwd");
        let inside = [cwd.join("src/main.rs")];
        let outside = [dir.path().join("elsewhere.txt")];
        let params = json!({"itemId": "edit_1"});
        let edits = RuntimeMode::AutoAcceptEdits;
        assert_eq!(
            decide(FILE_CHANGE, &params, &id(), &ctx(edits, &cwd, &inside)),
            Some(Decision::Respond(json!({"decision": "accept"})))
        );
        assert!(asks(decide(
            FILE_CHANGE,
            &params,
            &id(),
            &ctx(edits, &cwd, &outside)
        )));
        assert!(asks(decide(
            FILE_CHANGE,
            &params,
            &id(),
            &ctx(edits, &cwd, &[])
        )));
        let rooted = json!({"itemId": "edit_1", "grantRoot": "/"});
        assert!(asks(decide(
            FILE_CHANGE,
            &rooted,
            &id(),
            &ctx(edits, &cwd, &inside)
        )));
        assert!(asks(decide(
            COMMAND,
            &json!({"command": "ls"}),
            &id(),
            &ctx(edits, &cwd, &[])
        )));
        let escalation = json!({"permissions": {"network": {"enabled": true}}});
        assert!(asks(decide(
            PERMISSIONS,
            &escalation,
            &id(),
            &ctx(edits, &cwd, &[])
        )));
    }

    #[test]
    fn full_access_and_auto_answer_todays_way() {
        let cwd = Path::new("/w");
        let full = ctx(RuntimeMode::FullAccess, cwd, &[]);
        for method in [COMMAND, FILE_CHANGE] {
            assert_eq!(
                decide(method, &json!({}), &id(), &full),
                Some(Decision::Respond(json!({"decision": "accept"})))
            );
        }
        let permissions = json!({"network": {"enabled": true}});
        let escalation = json!({"permissions": permissions});
        assert_eq!(
            decide(PERMISSIONS, &escalation, &id(), &full),
            Some(Decision::Respond(
                json!({"scope": "turn", "permissions": permissions})
            ))
        );
        let auto = ctx(RuntimeMode::Auto, cwd, &[]);
        assert_eq!(
            decide(PERMISSIONS, &escalation, &id(), &auto),
            Some(Decision::Respond(
                json!({"scope": "turn", "permissions": permissions})
            ))
        );
        assert!(asks(decide(COMMAND, &json!({}), &id(), &auto)));
        assert!(asks(decide(FILE_CHANGE, &json!({}), &id(), &auto)));
        let supervised = ctx(RuntimeMode::Supervised, cwd, &[]);
        let Some(Decision::Ask { kind, .. }) = decide(PERMISSIONS, &escalation, &id(), &supervised)
        else {
            panic!("Supervised asks for an escalation");
        };
        assert_eq!(
            response(&kind, true),
            json!({"scope": "turn", "permissions": permissions})
        );
        assert_eq!(response(&kind, false), json!({"permissions": {}}));
    }

    #[test]
    fn text_runs_and_stopped_turns_decline_approvals_silently() {
        for (text_run, idle) in [(true, false), (false, true)] {
            let quiet = Context {
                text_run,
                idle,
                ..ctx(RuntimeMode::FullAccess, Path::new("/w"), &[])
            };
            assert_eq!(
                decide(COMMAND, &json!({}), &id(), &quiet),
                Some(Decision::Respond(json!({"decision": "decline"})))
            );
            assert_eq!(
                decide(PERMISSIONS, &json!({"permissions": {}}), &id(), &quiet),
                Some(Decision::Respond(json!({"permissions": {}})))
            );
        }
        let full = ctx(RuntimeMode::FullAccess, Path::new("/w"), &[]);
        assert_eq!(
            decide("future/requestApproval", &json!({}), &id(), &full),
            None
        );
    }

    #[test]
    fn mcp_confirmations_and_forms() {
        let confirm = json!({"serverName": "example", "mode": "form", "message": "Read this source?",
            "requestedSchema": {"type": "object", "properties": {"approved": {"type": "boolean"}}, "required": ["approved"]}});
        let full = ctx(RuntimeMode::FullAccess, Path::new("/w"), &[]);
        assert_eq!(
            decide(ELICITATION, &confirm, &id(), &full),
            Some(Decision::Respond(
                json!({"action": "accept", "content": {"approved": true}, "_meta": null})
            ))
        );
        let supervised = ctx(RuntimeMode::Supervised, Path::new("/w"), &[]);
        let Some(Decision::Ask { kind, event }) = decide(ELICITATION, &confirm, &id(), &supervised)
        else {
            panic!("a confirmation asks under Supervised");
        };
        assert_eq!(
            *event,
            HarnessEvent::ApprovalRequested {
                request_id: id(),
                title: "example: Read this source? — approved".into(),
                kind: Some("other".into()),
                call_id: None,
                preview: None,
            }
        );
        assert_eq!(
            response(&kind, false),
            json!({"action": "decline", "content": null, "_meta": null})
        );
        let form = json!({"mode": "form", "requestedSchema": {"type": "object",
            "properties": {"name": {"type": "string"}}, "required": ["name"]}});
        assert_eq!(
            decide(ELICITATION, &form, &id(), &full),
            Some(Decision::Notify {
                text: UNSUPPORTED_ELICITATION.into(),
                response: json!({"action": "cancel", "content": null, "_meta": null}),
            })
        );
    }

    fn confirmation_params(mode: &str, schema: Value) -> Value {
        json!({"mode": mode, "serverName": "example", "message": "Confirm access",
            "requestedSchema": schema})
    }

    fn boolean_schema() -> Value {
        json!({"type": "object",
            "properties": {"approved": {"type": "boolean", "title": "Read this source?", "default": false}},
            "required": ["approved"], "additionalProperties": false})
    }

    #[test]
    fn boolean_and_empty_confirmations_are_supported() {
        for mode in ["form", "openai/form", "openaiForm"] {
            assert_eq!(
                confirmation(&confirmation_params(mode, boolean_schema())),
                Some((
                    "example: Confirm access — Read this source?".into(),
                    json!({"approved": true})
                )),
                "{mode}"
            );
        }
        let empty = json!({"type": "object", "properties": {}, "required": []});
        assert_eq!(
            confirmation(&confirmation_params("form", empty)).map(|(_, content)| content),
            Some(json!({}))
        );
    }

    #[test]
    fn unsupported_schemas_and_browser_sign_in_are_not_confirmations() {
        let mut with_all_of = boolean_schema();
        with_all_of["allOf"] = json!([{"required": ["missing"]}]);
        for schema in [
            json!({"type": "object", "properties": {}, "required": ["missing"]}),
            json!({"type": "object", "properties": {}, "required": "approved"}),
            json!({"type": "object", "properties": {"approved": {"type": "string"}}}),
            json!({"type": "object", "properties": {"approved": {"type": "boolean", "const": false}}}),
            json!({"type": "object", "properties": {"approved": {"type": "boolean"}, "name": {"type": "string"}}}),
            with_all_of,
        ] {
            assert_eq!(
                confirmation(&confirmation_params("form", schema.clone())),
                None,
                "{schema}"
            );
        }
        assert_eq!(
            confirmation(&confirmation_params("url", boolean_schema())),
            None
        );
    }
}
