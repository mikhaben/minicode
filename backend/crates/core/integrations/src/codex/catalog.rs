use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};

use super::probe;
use super::protocol::{EFFORT, SERVICE_TIER, initialize_params, str_field};
use minicode_harness::api::{
    CatalogContext, HarnessError, ModelCatalog, ModelInfo, ModelSetting, SettingChoice,
};
use minicode_harness::shared::jsonrpc::{RpcClient, RpcError, with_timeout};
use minicode_harness::shared::output_tail::with_stderr;
use minicode_harness::shared::rpc_child::{RpcPipes, copy_out, serve, spawn_rpc};
use minicode_platform::process::CommandSpec;

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

const NOT_SIGNED_IN: &str = "Codex CLI is not authenticated. Run `codex login` and try again.";

const EFFORT_LABELS: [(&str, &str); 8] = [
    ("none", "None"),
    ("minimal", "Minimal"),
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra High"),
    ("max", "Max"),
    ("ultra", "Ultra"),
];

enum Failure {
    NotSignedIn,
    Other(String),
}

pub(crate) async fn discover(ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
    let spec = CommandSpec {
        program: ctx.binary.clone(),
        args: vec!["app-server".into()],
        cwd: ctx.cwd.clone(),
        env: ctx.env.clone(),
    };
    let (mut child, pipes) = spawn_rpc(spec, &ctx.guard, probe::options("codex-catalog"))?;
    let result = match pipes {
        Some(RpcPipes {
            rpc,
            incoming,
            stdout,
        }) => {
            let copy = copy_out(&mut child.stdout, stdout);
            let run = serve(&rpc, incoming, copy, list(&rpc), json!({}));
            let (result, tail) = with_stderr(
                &mut child.stderr,
                tokio::time::timeout(DISCOVERY_TIMEOUT, run),
            )
            .await;
            if !matches!(&result, Ok(Ok(_)))
                && let Some(diagnostic) = tail.text()
            {
                tracing::debug!(subsystem = "codex", %diagnostic, "catalog probe stderr");
            }
            match result {
                Ok(result) => result,
                Err(_) => Err(Failure::Other(format!(
                    "Codex didn't list its models within {} s (codex_catalog_timeout={} s)",
                    DISCOVERY_TIMEOUT.as_secs(),
                    DISCOVERY_TIMEOUT.as_secs()
                ))),
            }
        }
        None => Err(Failure::Other("Codex started without a stdin pipe".into())),
    };
    child.terminate().await;
    result.map_err(|failure| match failure {
        Failure::NotSignedIn => HarnessError::NotAuthenticated {
            hint: NOT_SIGNED_IN.into(),
        },
        Failure::Other(message) => HarnessError::Spawn { message },
    })
}

async fn list(rpc: &RpcClient) -> Result<ModelCatalog, Failure> {
    request(rpc, "initialize", initialize_params()).await?;
    rpc.notify("initialized", None)
        .map_err(|e| Failure::Other(e.to_string()))?;
    if let Ok(account) = request(rpc, "account/read", json!({})).await
        && account.get("account").is_none_or(Value::is_null)
        && account.get("requiresOpenaiAuth") == Some(&Value::Bool(true))
    {
        return Err(Failure::NotSignedIn);
    }
    let mut rows = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let params = match &cursor {
            Some(cursor) => json!({"cursor": cursor}),
            None => json!({}),
        };
        let page = request(rpc, "model/list", params).await?;
        rows.extend(
            page.get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        );
        cursor = str_field(&page, "nextCursor").map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(models(&rows))
}

async fn request(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, Failure> {
    let call = rpc
        .call(method, params)
        .map_err(|e| Failure::Other(e.to_string()))?;
    with_timeout(call, method, REQUEST_TIMEOUT)
        .await
        .map_err(|error| match error {
            RpcError::Remote { message, data, .. } => {
                match super::protocol::remote_refusal(message, data.as_deref()) {
                    HarnessError::NotAuthenticated { .. } => Failure::NotSignedIn,
                    other => Failure::Other(other.to_string()),
                }
            }
            RpcError::Timeout { .. } => Failure::Other(format!(
                "Codex didn't answer {method} within {} s (codex_catalog_request_timeout={} s)",
                REQUEST_TIMEOUT.as_secs(),
                REQUEST_TIMEOUT.as_secs()
            )),
            other => Failure::Other(other.to_string()),
        })
}

pub(crate) fn models(rows: &[Value]) -> ModelCatalog {
    let mut seen = HashSet::new();
    let mut models: Vec<ModelInfo> = rows
        .iter()
        .filter_map(model)
        .filter(|model| seen.insert(model.id.clone()))
        .collect();
    let default = rows
        .iter()
        .find(|row| row.get("isDefault") == Some(&Value::Bool(true)))
        .and_then(native_id);
    if let Some(at) = default.and_then(|id| models.iter().position(|m| m.id == id))
        && at > 0
    {
        let first = models.remove(at);
        models.insert(0, first);
    }
    models
}

fn native_id(row: &Value) -> Option<&str> {
    ["model", "slug", "id"]
        .iter()
        .find_map(|key| str_field(row, key))
}

fn model(row: &Value) -> Option<ModelInfo> {
    if row.get("hidden") == Some(&Value::Bool(true)) {
        return None;
    }
    let id = native_id(row)?.to_owned();
    let name = str_field(row, "displayName")
        .or_else(|| str_field(row, "name"))
        .unwrap_or(&id);
    Some(ModelInfo {
        name: display_name(name),
        description: str_field(row, "description").map(str::to_owned),
        provider: None,
        hidden: false,
        default: false,
        context_window: None,
        settings: settings(row),
        id,
    })
}

fn display_name(name: &str) -> String {
    let name = match name.get(..3) {
        Some(head) if head.eq_ignore_ascii_case("gpt") => format!("GPT{}", &name[3..]),
        _ => name.to_owned(),
    };
    let mut out = String::with_capacity(name.len());
    let mut after_dash = false;
    for c in name.chars() {
        out.push(if after_dash {
            c.to_ascii_uppercase()
        } else {
            c
        });
        after_dash = c == '-';
    }
    out
}

fn settings(row: &Value) -> Vec<ModelSetting> {
    let mut settings = Vec::new();
    let efforts: Vec<SettingChoice> = row
        .get("supportedReasoningEfforts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let value = match entry {
                Value::String(value) => value.as_str(),
                other => str_field(other, "reasoningEffort").or_else(|| str_field(other, "id"))?,
            };
            let known = EFFORT_LABELS
                .iter()
                .find(|(id, _)| *id == value)
                .map(|(_, l)| *l);
            let label = known.or_else(|| str_field(entry, "label")).unwrap_or(value);
            Some(SettingChoice::new(value, label))
        })
        .collect();
    if let Some(first) = efforts.first() {
        let default = str_field(row, "defaultReasoningEffort")
            .map_or_else(|| first.value.clone(), str::to_owned);
        settings.push(ModelSetting::select(EFFORT, "Reasoning", default, efforts));
    }
    let tiers = row
        .get("serviceTiers")
        .and_then(Value::as_array)
        .filter(|tiers| !tiers.is_empty())
        .or_else(|| row.get("additionalSpeedTiers").and_then(Value::as_array));
    let mut choices = vec![SettingChoice::new("default", "Standard")];
    for entry in tiers.into_iter().flatten() {
        let (value, label) = match entry {
            Value::String(value) => (value.as_str(), if value == "fast" { "Fast" } else { value }),
            other => {
                let Some(id) = str_field(other, "id") else {
                    continue;
                };
                (id, str_field(other, "name").unwrap_or(id))
            }
        };
        if value != "default" {
            choices.push(SettingChoice::new(value, label));
        }
    }
    if choices.len() > 1 {
        let wanted = str_field(row, "defaultServiceTier").unwrap_or("default");
        let default = if choices.iter().any(|c| c.value == wanted) {
            wanted
        } else {
            "default"
        };
        settings.push(ModelSetting::select(
            SERVICE_TIER,
            "Service Tier",
            default.into(),
            choices,
        ));
    }
    settings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_probe_answers_an_unsolicited_request_with_an_empty_result_and_returns_its_work() {
        let crate::test_helpers::UnsolicitedRequest {
            rpc,
            incoming,
            mut written,
            cli: _cli,
        } = crate::test_helpers::unsolicited_request(false).await;
        let reply = serve(
            &rpc,
            incoming,
            async {},
            crate::test_helpers::first_reply(&mut written),
            json!({}),
        )
        .await;
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["result"], json!({}));
    }

    #[test]
    fn rows_become_todays_models() {
        let rows = [
            json!({"id": "gpt-5.6-terra", "model": "gpt-5.6-terra", "displayName": "gpt-5.6-terra",
                "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "xhigh"}],
                "serviceTiers": [], "additionalSpeedTiers": ["fast"], "isDefault": false}),
            json!({"model": "gpt-6-astra", "displayName": "GPT-6-Astra", "isDefault": true,
                "supportedReasoningEfforts": ["medium"], "defaultReasoningEffort": "medium",
                "serviceTiers": [{"id": "priority", "name": "Fast"}]}),
            json!({"model": "secret", "hidden": true}),
            json!({"model": "gpt-6-astra", "displayName": "again"}),
        ];
        let models = models(&rows);
        let names: Vec<(&str, &str)> = models
            .iter()
            .map(|m| (m.id.as_str(), m.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("gpt-6-astra", "GPT-6-Astra"),
                ("gpt-5.6-terra", "GPT-5.6-Terra")
            ]
        );
        let terra = &models[1];
        assert_eq!(terra.settings[0].id, EFFORT);
        assert_eq!(terra.settings[0].options[1].label, "Extra High");
        assert_eq!(terra.settings[1].options[1].label, "Fast");
        assert_eq!(models[0].settings[1].options[1].value, "priority");
    }

    #[test]
    fn models_carry_reasoning_and_service_tier_settings() {
        let models = models(&[
            json!({"model": "gpt-5.6-luna", "displayName": "gpt-5.6-luna",
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "medium"}, {"reasoningEffort": "high"}],
                "serviceTiers": [{"id": "fast", "name": "Fast"}], "defaultServiceTier": "default"}),
            json!({"model": "gpt-5.6-terra", "displayName": "gpt-5.6-terra", "isDefault": true,
                "supportedReasoningEfforts": []}),
        ]);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["gpt-5.6-terra", "gpt-5.6-luna"]);
        let luna = &models[1];
        let settings: Vec<&str> = luna.settings.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(settings, [EFFORT, SERVICE_TIER]);
        assert_eq!(luna.settings[0].default, "medium");
    }
}
