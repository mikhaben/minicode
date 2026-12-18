mod refresh;
use minicode_harness::api::ModelInfo;
use minicode_protocol::sessions::ModelProvider;

use super::*;

fn info(id: &str, provider: (&str, &str), hidden: bool) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        name: id.into(),
        description: None,
        provider: Some(ModelProvider {
            id: provider.0.into(),
            name: provider.1.into(),
        }),
        hidden,
        default: false,
        context_window: None,
        settings: Vec::new(),
    }
}

#[test]
fn models_keep_their_provider_and_hidden_ones_stay_out_of_the_list() {
    let found = agent_models(
        HarnessId::new("pi"),
        None,
        vec![
            info(
                "openrouter/openai/gpt-5",
                ("openrouter", "OpenRouter"),
                true,
            ),
            info(
                "openai-codex/gpt-6-luna",
                ("openai-codex", "OpenAI Codex"),
                false,
            ),
        ],
    );
    let ids = |models: &[AgentModel]| -> Vec<String> {
        models.iter().map(|model| model.id.clone()).collect()
    };
    assert_eq!(
        ids(&found.models),
        ["pi:openrouter/openai/gpt-5", "pi:openai-codex/gpt-6-luna"]
    );
    assert_eq!(ids(&found.listed), ["pi:openai-codex/gpt-6-luna"]);
    assert_eq!(
        found.listed[0].provider,
        Some(ModelProvider {
            id: "openai-codex".into(),
            name: "OpenAI Codex".into()
        })
    );
}
