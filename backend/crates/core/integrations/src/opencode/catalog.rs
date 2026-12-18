use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;

use super::api::describe;
use super::protocol::HIDDEN_AGENTS;
use super::server;
use super::v2::V2;
use minicode_harness::api::{
    CatalogContext, HarnessError, ModelCatalog, ModelInfo, ModelSetting, SettingChoice,
};
use minicode_harness::shared::http_sse::HttpError;
use minicode_protocol::sessions::ModelProvider;

#[derive(Debug, Clone, PartialEq)]
struct Listed {
    provider: String,
    id: String,
    name: Option<String>,
    variants: Vec<String>,
    context: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Agent {
    name: String,
    mode: String,
    hidden: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Windows(Arc<Mutex<BTreeMap<String, u64>>>);

impl Windows {
    pub(crate) fn record(&self, catalog: &ModelCatalog) {
        let mut windows = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for model in catalog {
            match model.context_window {
                Some(window) => windows.insert(model.id.clone(), window),
                None => windows.remove(&model.id),
            };
        }
    }

    pub(crate) fn of(&self, model: &str) -> Option<u64> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(model)
            .copied()
    }
}

pub(crate) const DEFAULT_VARIANT: &str = "default";

pub(crate) fn chosen_variant(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|variant| !variant.is_empty() && *variant != DEFAULT_VARIANT)
        .map(str::to_owned)
}

const MODEL_LIST_TRIES: u32 = 5;
const MODEL_LIST_RETRY: Duration = Duration::from_secs(2);

pub(crate) async fn discover(ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
    server::require_v2(&ctx.binary, &ctx.env, &ctx.guard).await?;
    let (models, agents) = from_server(&ctx).await?;
    Ok(flatten(models, &agents))
}

async fn from_server(ctx: &CatalogContext) -> Result<(Vec<Listed>, Vec<Agent>), HarnessError> {
    let mut started = server::start(&ctx.binary, &ctx.cwd, &ctx.env, &ctx.guard).await?;
    let client = V2::new(started.http.clone(), ctx.cwd.clone(), false);
    let listed = async {
        client.require_auth().await?;
        let models = settled_models(|| client.list_models())
            .await
            .map_err(|e| format!("OpenCode's model list failed: {}", describe(&e)))?;
        let agents = client
            .list_agents()
            .await
            .map_err(|e| format!("OpenCode's agent list failed: {}", describe(&e)))?;
        Ok::<_, String>((models, agents))
    }
    .await;
    started.child.terminate().await;
    let (models, agents) = listed.map_err(|message| HarnessError::Spawn { message })?;
    Ok((
        models.iter().filter_map(v2_model).collect(),
        agents.iter().filter_map(v2_agent).collect(),
    ))
}

async fn settled_models<F, Fut>(mut list: F) -> Result<Vec<Value>, HttpError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Vec<Value>, HttpError>>,
{
    let mut tries = 1;
    loop {
        let models = list().await?;
        if !models.is_empty() {
            return Ok(models);
        }
        if tries == MODEL_LIST_TRIES {
            tracing::warn!(
                event = "harness.model_list_empty",
                subsystem = "opencode",
                "opencode model list empty, tries={MODEL_LIST_TRIES}"
            );
            return Ok(models);
        }
        tries += 1;
        tokio::time::sleep(MODEL_LIST_RETRY).await;
    }
}

fn v2_model(row: &Value) -> Option<Listed> {
    if row.get("enabled") != Some(&Value::Bool(true)) {
        return None;
    }
    Some(Listed {
        provider: text(row, "providerID")?,
        id: text(row, "id")?,
        name: text(row, "name"),
        variants: row
            .get("variants")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|variant| text(variant, "id"))
            .collect(),
        context: row.pointer("/limit/context").and_then(Value::as_u64),
    })
}

fn v2_agent(row: &Value) -> Option<Agent> {
    let name = text(row, "id")?;
    let mode = text(row, "mode")?;
    let hidden =
        row.get("hidden") == Some(&Value::Bool(true)) || HIDDEN_AGENTS.contains(&name.as_str());
    Some(Agent { name, mode, hidden })
}

fn flatten(models: Vec<Listed>, agents: &[Agent]) -> ModelCatalog {
    let primary: Vec<&Agent> = agents
        .iter()
        .filter(|agent| !agent.hidden && matches!(agent.mode.as_str(), "primary" | "all"))
        .collect();
    let mut infos: Vec<ModelInfo> = models
        .into_iter()
        .map(|model| {
            let mut settings = Vec::new();
            let variants = sorted_variants(&model.variants);
            if let Some(first) = variants.first() {
                let default =
                    default_variant(&model.provider, &variants).unwrap_or_else(|| first.clone());
                let options = std::iter::once(DEFAULT_VARIANT)
                    .chain(
                        variants
                            .iter()
                            .map(String::as_str)
                            .filter(|value| *value != DEFAULT_VARIANT),
                    )
                    .map(|value| SettingChoice::new(value, variant_label(value)))
                    .collect();
                settings.push(ModelSetting::select("variant", "Variant", default, options));
            }
            if let Some(first) = primary.first() {
                let default = primary
                    .iter()
                    .find(|agent| agent.name == "build")
                    .unwrap_or(first)
                    .name
                    .clone();
                let options = primary
                    .iter()
                    .map(|agent| SettingChoice::new(&agent.name, title_case(&agent.name)))
                    .collect();
                settings.push(ModelSetting::select("agent", "Agent", default, options));
            }
            let name = model
                .name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map_or_else(|| title_case(&model.id), str::to_owned);
            ModelInfo {
                id: format!("{}/{}", model.provider, model.id),
                name,
                description: None,
                provider: Some(ModelProvider {
                    name: provider_name(&model.provider),
                    id: model.provider,
                }),
                hidden: false,
                default: false,
                context_window: model.context.filter(|n| *n > 0),
                settings,
            }
        })
        .collect();
    infos.sort_by(|a, b| a.name.cmp(&b.name));
    infos
}

fn provider_name(provider: &str) -> String {
    match provider {
        "opencode" => "OpenCode".into(),
        "opencode-go" => "OpenCode Go".into(),
        "openai" => "OpenAI".into(),
        "xai" => "xAI".into(),
        "github-copilot" => "GitHub Copilot".into(),
        other => title_case(other),
    }
}

fn title_case(value: &str) -> String {
    value
        .split(['-', '_', '/'])
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            let mut chars = segment.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().collect::<String>() + chars.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

const VARIANT_ORDER: [&str; 10] = [
    "none",
    "thinking",
    "minimal",
    "low",
    "medium",
    "high",
    "xhigh",
    "extra-high",
    "max",
    "ultra",
];

fn sorted_variants(values: &[String]) -> Vec<String> {
    let rank = |value: &str| {
        VARIANT_ORDER
            .iter()
            .position(|known| *known == value.to_lowercase())
            .unwrap_or(usize::MAX)
    };
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    sorted
}

fn default_variant(provider: &str, variants: &[String]) -> Option<String> {
    let has = |value: &str| variants.iter().any(|v| v == value);
    if variants.len() == 1 {
        return variants.first().cloned();
    }
    if provider == "anthropic" || provider.starts_with("google") {
        return has("high").then(|| "high".into());
    }
    ["medium", "high"]
        .into_iter()
        .find(|value| has(value))
        .map(str::to_owned)
}

fn variant_label(value: &str) -> String {
    let labels = BTreeMap::from([
        (DEFAULT_VARIANT, "Default"),
        ("none", "None"),
        ("thinking", "Thinking"),
        ("minimal", "Minimal"),
        ("low", "Low"),
        ("medium", "Medium"),
        ("high", "High"),
        ("xhigh", "Extra High"),
        ("extra-high", "Extra High"),
        ("max", "Max"),
        ("ultra", "Ultra"),
    ]);
    labels
        .get(value)
        .or_else(|| labels.get(value.to_lowercase().as_str()))
        .map_or_else(|| title_case(value), |label| (*label).to_owned())
}

fn text(value: &Value, key: &str) -> Option<String> {
    minicode_harness::shared::json::str_field(value, key).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn values(setting: &ModelSetting) -> Vec<&str> {
        setting.options.iter().map(|o| o.value.as_str()).collect()
    }

    #[test]
    fn listed_models_flatten_with_their_variants_and_agents() {
        let rows = [
            json!({"providerID": "opencode", "id": "glm-5", "name": "GLM 5", "enabled": true,
                "variants": [{"id": "high"}, {"id": "medium"}]}),
            json!({"providerID": "anthropic", "id": "claude-sonnet-4-6",
                "name": "Claude Sonnet 4.6", "enabled": true, "variants": [{"id": "high"}]}),
            json!({"providerID": "openrouter", "id": "anthropic/claude", "name": "Claude",
                "enabled": true, "limit": {"context": 128000}}),
        ];
        let agents = [
            json!({"id": "plan", "mode": "primary"}),
            json!({"id": "build", "mode": "primary"}),
            json!({"id": "title", "mode": "primary"}),
            json!({"id": "explore", "mode": "subagent"}),
        ];
        let models = flatten(
            rows.iter().filter_map(v2_model).collect(),
            &agents.iter().filter_map(v2_agent).collect::<Vec<_>>(),
        );
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "openrouter/anthropic/claude",
                "anthropic/claude-sonnet-4-6",
                "opencode/glm-5"
            ]
        );
        assert_eq!(models[0].context_window, Some(128_000));
        let providers: Vec<_> = models
            .iter()
            .map(|m| {
                m.provider
                    .as_ref()
                    .map(|p| (p.id.as_str(), p.name.as_str()))
            })
            .collect();
        assert_eq!(
            providers,
            [
                Some(("openrouter", "Openrouter")),
                Some(("anthropic", "Anthropic")),
                Some(("opencode", "OpenCode"))
            ]
        );
        assert!(models[2].settings.iter().any(|s| s.id == "variant"));
        let agent = models[1].settings.iter().find(|s| s.id == "agent");
        assert_eq!(agent.map(|a| a.default.as_str()), Some("build"));
        assert_eq!(agent.map(values), Some(vec!["plan", "build"]));
    }

    #[test]
    fn variants_sort_by_effort_with_familiar_labels() {
        let listed = Listed {
            provider: "some-cloud".into(),
            id: "spark-1".into(),
            name: Some("Spark 1".into()),
            variants: ["high", "minimal", "xhigh", "low", "medium"]
                .map(String::from)
                .to_vec(),
            context: None,
        };
        let [model] = flatten(vec![listed], &[]).try_into().expect("one model");
        let variant = &model.settings[0];
        assert_eq!(
            values(variant),
            ["default", "minimal", "low", "medium", "high", "xhigh"]
        );
        let labels: Vec<&str> = variant.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Default", "Minimal", "Low", "Medium", "High", "Extra High"]
        );
        assert_eq!(chosen_variant(Some("default")), None);
        assert_eq!(chosen_variant(Some(" high ")), Some("high".into()));
        assert_eq!(variant.default, "medium");
        let two = |values: &[&str]| values.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            default_variant("anthropic", &two(&["low", "high"])),
            Some("high".into())
        );
        assert_eq!(
            default_variant("some-cloud", &two(&["low", "high"])),
            Some("high".into())
        );
        assert_eq!(default_variant("some-cloud", &two(&["low", "xhigh"])), None);
        assert_eq!(variant_label("extra-high"), "Extra High");
    }

    #[test]
    fn thinking_follows_none() {
        assert_eq!(
            sorted_variants(&["thinking", "high", "none"].map(String::from)),
            ["none", "thinking", "high"]
        );
        assert_eq!(variant_label("thinking"), "Thinking");
    }

    struct Warnings(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    struct Message<'a>(&'a mut Vec<String>);

    impl tracing::field::Visit for Message<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0.push(format!("{value:?}"));
            }
        }
    }

    impl tracing::Subscriber for Warnings {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if *event.metadata().level() == tracing::Level::WARN {
                event.record(&mut Message(&mut self.0.lock().unwrap()));
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    async fn ask(answers: Vec<Vec<Value>>) -> (Vec<Value>, usize, Duration, Vec<String>) {
        let warnings = std::sync::Arc::default();
        let _capture = tracing::subscriber::set_default(Warnings(std::sync::Arc::clone(&warnings)));
        let asked = std::cell::Cell::new(0);
        let start = tokio::time::Instant::now();
        let models = settled_models(|| {
            let answer = answers[asked.get()].clone();
            asked.set(asked.get() + 1);
            async move { Ok(answer) }
        })
        .await
        .expect("listed");
        let warnings = warnings.lock().unwrap().clone();
        (models, asked.get(), start.elapsed(), warnings)
    }

    #[tokio::test(start_paused = true)]
    async fn an_empty_first_model_list_is_asked_again() {
        let model = json!({"providerID": "openai", "id": "gpt-5", "enabled": true});
        let (models, asked, took, warnings) = ask(vec![vec![], vec![], vec![model.clone()]]).await;
        assert_eq!((models, asked), (vec![model], 3));
        assert_eq!(took, Duration::from_secs(4));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn an_always_empty_model_list_stands_after_five_asks() {
        let (models, asked, took, warnings) = ask(vec![Vec::new(); 6]).await;
        assert_eq!((models.len(), asked), (0, 5));
        assert_eq!(took, Duration::from_secs(8));
        assert_eq!(warnings, ["opencode model list empty, tries=5"]);
    }

    #[test]
    fn providers_have_familiar_names() {
        assert_eq!(provider_name("opencode-go"), "OpenCode Go");
        assert_eq!(provider_name("openai"), "OpenAI");
        assert_eq!(provider_name("acme-cloud"), "Acme Cloud");
    }

    #[test]
    fn disabled_2x_models_and_hidden_agents_are_left_out() {
        assert!(
            v2_model(&json!({"providerID": "openai", "id": "off", "enabled": false})).is_none()
        );
        let model = v2_model(
            &json!({"providerID": "openai", "id": "gpt-5", "enabled": true,
            "variants": [{"id": "high"}], "limit": {"context": 128000}}),
        );
        assert_eq!(model.map(|m| m.variants), Some(vec!["high".to_owned()]));
        assert_eq!(
            v2_agent(&json!({"id": "summary", "mode": "primary"})).map(|a| a.hidden),
            Some(true)
        );
    }
}
