use serde_json::{Value, json};

use super::extension::CHECKPOINT_TITLE;
use minicode_harness::api::{CallEnd, EditReceipt, GateCall, PatchRule, Written};
use minicode_harness::shared::gate_ops::GateOp;

pub(crate) fn checkpoint(frame: &Value) -> Option<(GateOp, Value)> {
    if frame.get("method").and_then(Value::as_str) != Some("input")
        || frame.get("title").and_then(Value::as_str) != Some(CHECKPOINT_TITLE)
    {
        return None;
    }
    let id = frame.get("id").and_then(Value::as_str)?;
    let reply = json!({"type": "extension_ui_response", "id": id, "value": "proceed"});
    let payload: Value = frame
        .get("placeholder")
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or(Value::Null);
    Some((op(&payload), reply))
}

fn op(payload: &Value) -> GateOp {
    let event = payload.get("event").unwrap_or(&Value::Null);
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let Some(call_id) = text(event, "toolCallId") else {
        return GateOp::None;
    };
    let input = event.get("input").unwrap_or(&Value::Null);
    let path = text(input, "path");
    match payload.get("phase").and_then(Value::as_str) {
        Some("tool_call") => GateOp::Before(GateCall {
            call_id,
            paths: path.into_iter().collect(),
        }),
        Some("tool_result") => {
            if event.get("isError").and_then(Value::as_bool) == Some(true) {
                return GateOp::Closed {
                    call_id,
                    end: CallEnd::Failed,
                };
            }
            let written = match text(event, "toolName").as_deref() {
                Some("edit") => match event.pointer("/details/patch").and_then(Value::as_str) {
                    Some(patch) => Written::Patch {
                        patch: patch.to_owned(),
                        rule: PatchRule::PiNormalized,
                    },
                    None => Written::Unknown,
                },
                Some("write") => match text(input, "content") {
                    Some(content) => Written::Text {
                        content,
                        rule: PatchRule::Exact,
                    },
                    None => Written::Unknown,
                },
                _ => Written::Unknown,
            };
            let receipts = path
                .map(|path| EditReceipt {
                    path,
                    original: None,
                    written,
                })
                .into_iter()
                .collect();
            GateOp::After { call_id, receipts }
        }
        _ => GateOp::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(payload: Value) -> Option<GateOp> {
        let frame = json!({"method": "input", "title": CHECKPOINT_TITLE, "id": "ui-1", "placeholder": payload.to_string()});
        checkpoint(&frame).map(|(op, reply)| {
            assert_eq!(
                reply,
                json!({"type": "extension_ui_response", "id": "ui-1", "value": "proceed"})
            );
            op
        })
    }

    fn after(written: Written) -> Option<GateOp> {
        Some(GateOp::After {
            call_id: "call".into(),
            receipts: vec![EditReceipt {
                path: "/w/a.rs".into(),
                original: None,
                written,
            }],
        })
    }

    #[test]
    fn each_checkpoint_phase_and_tool_makes_its_exact_gate_op() {
        let event = |name: &str, extra: Value| {
            let mut event = json!({"toolCallId": "call", "toolName": name, "input": {"path": "/w/a.rs", "content": "new"}});
            event
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            event
        };
        assert_eq!(
            frame(json!({"phase": "tool_call", "event": event("edit", json!({}))})),
            Some(GateOp::Before(GateCall {
                call_id: "call".into(),
                paths: vec!["/w/a.rs".into()],
            }))
        );
        assert_eq!(
            frame(
                json!({"phase": "tool_result", "event": event("edit", json!({"isError": true}))})
            ),
            Some(GateOp::Closed {
                call_id: "call".into(),
                end: CallEnd::Failed,
            })
        );
        assert_eq!(
            frame(
                json!({"phase": "tool_result", "event": event("edit", json!({"details": {"patch": "@@"}}))})
            ),
            after(Written::Patch {
                patch: "@@".into(),
                rule: PatchRule::PiNormalized,
            })
        );
        assert_eq!(
            frame(json!({"phase": "tool_result", "event": event("edit", json!({}))})),
            after(Written::Unknown)
        );
        assert_eq!(
            frame(json!({"phase": "tool_result", "event": event("write", json!({}))})),
            after(Written::Text {
                content: "new".into(),
                rule: PatchRule::Exact,
            })
        );
        assert_eq!(
            frame(json!({"phase": "tool_result", "event": event("bash", json!({}))})),
            after(Written::Unknown)
        );
        assert_eq!(
            frame(json!({"phase": "other", "event": event("edit", json!({}))})),
            Some(GateOp::None)
        );
        assert_eq!(
            checkpoint(&json!({"method": "input", "title": "other"})),
            None
        );
    }
}
