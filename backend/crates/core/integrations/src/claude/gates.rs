use serde_json::{Value, json};

use minicode_harness::api::{CallEnd, EditReceipt, GATE_TIMEOUT_S, GateCall, PatchRule, Written};
pub(crate) use minicode_harness::shared::gate_ops::GateOp;

const MATCHER: &str = "Edit|Write|MultiEdit|NotebookEdit";

const PRE: &str = "minicode-checkpoint-pre";
const POST: &str = "minicode-checkpoint-post";
const FAILURE: &str = "minicode-checkpoint-failure";

pub(crate) fn initialize_hooks() -> Value {
    let hook = |id: &str| json!([{"matcher": MATCHER, "hookCallbackIds": [id], "timeout": GATE_TIMEOUT_S}]);
    json!({
        "PreToolUse": hook(PRE),
        "PostToolUse": hook(POST),
        "PostToolUseFailure": hook(FAILURE),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Gate {
    pub op: GateOp,
    pub reply: Value,
}

fn str_at<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn unified(hunks: &Value) -> Option<String> {
    let mut out = String::new();
    for hunk in hunks.as_array()? {
        let number = |key: &str| hunk.get(key).and_then(Value::as_u64);
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            number("oldStart")?,
            number("oldLines")?,
            number("newStart")?,
            number("newLines")?
        ));
        for line in hunk.get("lines")?.as_array()? {
            out.push_str(line.as_str()?);
            out.push('\n');
        }
    }
    Some(out)
}

fn receipt(tool: &str, path: &str, input: &Value, response: &Value) -> EditReceipt {
    let original = |key: &str| str_at(response, key).map(str::to_owned);
    if response.get("staged").and_then(Value::as_bool) == Some(true) {
        return EditReceipt {
            path: path.to_owned(),
            original: None,
            written: Written::Nothing,
        };
    }
    let (original, written) = match tool {
        "Edit" | "MultiEdit" => match response.get("structuredPatch").and_then(unified) {
            Some(patch) => (
                original("originalFile"),
                Written::Patch {
                    patch,
                    rule: PatchRule::ClaudeNormalized,
                },
            ),
            None => (None, Written::Unknown),
        },
        "Write" => match str_at(input, "content") {
            Some(content) => (
                original("originalFile"),
                Written::Text {
                    content: content.to_owned(),
                    rule: PatchRule::ClaudeNormalized,
                },
            ),
            None => (None, Written::Unknown),
        },
        "NotebookEdit" => match str_at(response, "updated_file") {
            Some(content) => (
                original("original_file"),
                Written::Text {
                    content: content.to_owned(),
                    rule: PatchRule::Exact,
                },
            ),
            None => (None, Written::Unknown),
        },
        _ => (None, Written::Unknown),
    };
    EditReceipt {
        path: path.to_owned(),
        original,
        written,
    }
}

pub(crate) fn hook_op(callback: &str, input: &Value) -> GateOp {
    let Some(call_id) = str_at(input, "tool_use_id").map(str::to_owned) else {
        return GateOp::None;
    };
    let tool = str_at(input, "tool_name").unwrap_or_default();
    let tool_input = input.get("tool_input").unwrap_or(&Value::Null);
    let path = str_at(tool_input, "file_path")
        .or_else(|| str_at(tool_input, "notebook_path"))
        .map(str::to_owned);
    match callback {
        PRE => GateOp::Before(GateCall {
            call_id,
            paths: path.into_iter().collect(),
        }),
        POST => {
            let response = input.get("tool_response").unwrap_or(&Value::Null);
            let receipts = path
                .map(|path| receipt(tool, &path, tool_input, response))
                .into_iter()
                .collect();
            GateOp::After { call_id, receipts }
        }
        FAILURE => GateOp::Closed {
            call_id,
            end: CallEnd::Failed,
        },
        _ => GateOp::None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn post(tool: &str, tool_input: Value, response: Value) -> GateOp {
        hook_op(
            POST,
            &json!({"tool_use_id": "call", "tool_name": tool, "tool_input": tool_input, "tool_response": response}),
        )
    }

    fn after(original: Option<&str>, written: Written) -> GateOp {
        GateOp::After {
            call_id: "call".into(),
            receipts: vec![EditReceipt {
                path: "/w/a.rs".into(),
                original: original.map(str::to_owned),
                written,
            }],
        }
    }

    #[test]
    fn each_hook_phase_and_tool_makes_its_exact_gate_op() {
        let file = json!({"file_path": "/w/a.rs", "content": "new"});
        assert_eq!(
            hook_op(PRE, &json!({"tool_use_id": "call", "tool_input": file})),
            GateOp::Before(GateCall {
                call_id: "call".into(),
                paths: vec!["/w/a.rs".into()],
            })
        );
        assert_eq!(
            hook_op(FAILURE, &json!({"tool_use_id": "call"})),
            GateOp::Closed {
                call_id: "call".into(),
                end: CallEnd::Failed,
            }
        );
        assert_eq!(hook_op(PRE, &json!({})), GateOp::None);
        let hunks = json!([{"oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1, "lines": ["-a", "+b"]}]);
        assert_eq!(
            post(
                "Edit",
                file.clone(),
                json!({"structuredPatch": hunks, "originalFile": "a"})
            ),
            after(
                Some("a"),
                Written::Patch {
                    patch: "@@ -1,1 +1,1 @@\n-a\n+b\n".into(),
                    rule: PatchRule::ClaudeNormalized,
                }
            )
        );
        assert_eq!(
            post("Edit", file.clone(), json!({})),
            after(None, Written::Unknown)
        );
        assert_eq!(
            post("Write", file.clone(), json!({"originalFile": "old"})),
            after(
                Some("old"),
                Written::Text {
                    content: "new".into(),
                    rule: PatchRule::ClaudeNormalized,
                }
            )
        );
        assert_eq!(
            post(
                "NotebookEdit",
                json!({"notebook_path": "/w/a.rs"}),
                json!({"updated_file": "cells", "original_file": "before"})
            ),
            after(
                Some("before"),
                Written::Text {
                    content: "cells".into(),
                    rule: PatchRule::Exact,
                }
            )
        );
        assert_eq!(
            post(
                "Write",
                file.clone(),
                json!({"staged": true, "originalFile": "old"})
            ),
            after(None, Written::Nothing)
        );
        assert_eq!(post("Bash", file, json!({})), after(None, Written::Unknown));
    }
}
