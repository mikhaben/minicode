use std::collections::BTreeMap;
use std::sync::Arc;

use minicode_harness::api::ModelRules;
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::AgentModel;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelOverlay {
    rules: Arc<[(HarnessId, ModelRules)]>,
    bundled: Arc<[AgentModel]>,
    live: BTreeMap<HarnessId, Vec<AgentModel>>,
    defaults: BTreeMap<HarnessId, String>,
}

impl ModelOverlay {
    pub fn new(rules: Vec<(HarnessId, ModelRules)>) -> ModelOverlay {
        let bundled = rules
            .iter()
            .flat_map(|(harness, rules)| {
                rules
                    .bundled
                    .iter()
                    .map(|bundled| model(bundled.id, *harness, bundled.name, bundled.native_id))
            })
            .collect();
        ModelOverlay {
            rules: rules.into(),
            bundled,
            live: BTreeMap::new(),
            defaults: BTreeMap::new(),
        }
    }

    fn rules(&self, harness: HarnessId) -> ModelRules {
        self.rules
            .iter()
            .find(|(id, _)| *id == harness)
            .map(|(_, rules)| *rules)
            .unwrap_or_default()
    }

    pub fn set(&mut self, harness: HarnessId, models: Vec<AgentModel>) {
        if !models.is_empty() {
            self.live.insert(harness, models);
        }
    }

    pub fn set_default(&mut self, harness: HarnessId, id: String) {
        self.defaults.insert(harness, id);
    }

    pub fn harness_default(&self, harness: HarnessId) -> Option<&AgentModel> {
        let id = self.defaults.get(&harness)?;
        self.models_for(harness)
            .into_iter()
            .find(|model| model.id == *id)
    }

    pub fn models_for(&self, harness: HarnessId) -> Vec<&AgentModel> {
        match self.live.get(&harness) {
            Some(models) => models.iter().collect(),
            None => self
                .bundled
                .iter()
                .filter(|model| model.harness == harness)
                .collect(),
        }
    }

    fn find(&self, id: &str) -> Option<&AgentModel> {
        self.rules
            .iter()
            .flat_map(|(harness, _)| self.models_for(*harness))
            .find(|model| model.id == id)
    }

    fn bundled(&self, id: &str) -> Option<&AgentModel> {
        self.bundled.iter().find(|model| model.id == id)
    }

    fn default_id(&self, harness: HarnessId) -> String {
        let rules = self.rules(harness);
        let Some(models) = self.live.get(&harness) else {
            return rules.default_id.to_owned();
        };
        if rules.default_first_discovered {
            return models.first().map(|m| m.id.clone()).unwrap_or_default();
        }
        let by_native = |native: &str| {
            models
                .iter()
                .find(|model| model.native_id.as_deref() == Some(native))
        };
        rules
            .preferred_natives
            .iter()
            .find_map(|native| by_native(native))
            .or_else(|| models.iter().find(|model| model.id == rules.default_id))
            .or_else(|| models.first())
            .map_or_else(|| rules.default_id.to_owned(), |m| m.id.clone())
    }

    fn comparable<'a>(&self, harness: HarnessId, id: &'a str) -> &'a str {
        match self.rules(harness).native_prefix {
            Some(prefix) => id.strip_prefix(prefix).unwrap_or(id),
            None => id,
        }
    }

    fn prefixed_native(&self, harness: HarnessId, native: String) -> String {
        match self.rules(harness).native_prefix {
            Some(prefix)
                if !native.is_empty() && !native.starts_with(prefix) && has_digit(&native) =>
            {
                format!("{prefix}{native}")
            }
            _ => native,
        }
    }

    fn native_id_for_unknown_key(&self, id: &str) -> String {
        let trimmed = id.trim();
        let slug = native_id_from(trimmed);
        let prefix = trimmed.split_once(':').and_then(|(harness, _)| {
            let harness = harness.to_lowercase();
            self.rules
                .iter()
                .find(|(id, rules)| id.as_str() == harness && rules.keep_unknown_versions)
                .and_then(|(_, rules)| rules.native_prefix)
        });
        let Some(prefix) = prefix else {
            return slug.to_owned();
        };
        let mut hyphenated = String::with_capacity(slug.len());
        let mut chars = slug.chars().peekable();
        while let Some(c) = chars.next() {
            let before_digit = chars.peek().is_some_and(char::is_ascii_digit);
            hyphenated.push(if c == '.' && before_digit { '-' } else { c });
        }
        if hyphenated.is_empty() || hyphenated.starts_with(prefix) || !has_digit(&hyphenated) {
            hyphenated
        } else {
            format!("{prefix}{hyphenated}")
        }
    }
}

pub fn resolve_model(overlay: &ModelOverlay, harness: HarnessId, id: Option<&str>) -> AgentModel {
    let rules = overlay.rules(harness);
    let available = overlay.models_for(harness);
    if let Some(id) = id.filter(|id| !id.is_empty()) {
        if let Some(exact) = overlay.find(id)
            && exact.harness == harness
        {
            return exact.clone();
        }
        let slug = native_id_from(id);
        if let Some(model) = available.iter().find(|model| native_of(model) == slug) {
            return (*model).clone();
        }
        if let Some(alias) = rules.aliases.iter().find(|alias| alias.slug == slug) {
            return model(
                &format!("{}:{slug}", harness.as_str()),
                harness,
                alias.name,
                Some(slug),
            );
        }
        let wanted = overlay.comparable(harness, slug);
        let hits: Vec<&AgentModel> = available
            .iter()
            .copied()
            .filter(|model| {
                let native = native_of(model);
                let native = overlay.comparable(harness, &native);
                native.starts_with(wanted) || wanted.starts_with(native)
            })
            .collect();
        if has_digit(wanted) {
            if let Some(same) = hits
                .iter()
                .find(|model| overlay.comparable(harness, &native_of(model)) == wanted)
            {
                return (*same).clone();
            }
            if rules.single_unversioned_fallback
                && let [only] = hits.as_slice()
                && !has_digit(overlay.comparable(harness, &native_of(only)))
            {
                return (*only).clone();
            }
        } else if let Some(first) = hits.first() {
            return (*first).clone();
        }
        if let Some(bundled) = overlay.bundled(id)
            && bundled.harness == harness
        {
            return bundled.clone();
        }
        let requested = id.trim();
        if rules.keep_unknown_versions && is_concrete_key(harness, requested) {
            let native = overlay.native_id_for_unknown_key(requested);
            return model(requested, harness, &native, Some(&native));
        }
    }
    if available.is_empty() {
        let requested = id.map(str::trim).unwrap_or("");
        let own =
            !requested.contains(':') || requested.starts_with(&format!("{}:", harness.as_str()));
        let model_id = if own { requested } else { "" };
        let native = native_id_from(model_id);
        let name = if native.is_empty() {
            capitalize(harness.as_str())
        } else {
            readable_native_name(native)
        };
        return model(model_id, harness, &name, Some(native));
    }
    let fallback = overlay.default_id(harness);
    let fallback = (!fallback.is_empty())
        .then(|| overlay.find(&fallback))
        .flatten();
    fallback.unwrap_or(available[0]).clone()
}

fn model(id: &str, harness: HarnessId, name: &str, native_id: Option<&str>) -> AgentModel {
    AgentModel {
        id: id.to_owned(),
        harness,
        name: name.to_owned(),
        native_id: native_id.map(str::to_owned),
        provider: None,
        settings: Vec::new(),
        context_window: None,
    }
}

fn native_id_from(id: &str) -> &str {
    let trimmed = id.trim();
    let slug = trimmed.split_once(':').map_or(trimmed, |(_, slug)| slug);
    slug.split_once('[').map_or(slug, |(slug, _)| slug)
}

pub fn native_model_id(overlay: &ModelOverlay, id: &str) -> String {
    let known = overlay.find(id).or_else(|| overlay.bundled(id));
    match known {
        Some(model) => overlay.prefixed_native(model.harness, native_of(model)),
        None => overlay.native_id_for_unknown_key(id),
    }
}

pub fn native_of(model: &AgentModel) -> String {
    model
        .native_id
        .clone()
        .unwrap_or_else(|| native_id_from(&model.id).to_owned())
}

fn has_digit(value: &str) -> bool {
    value.chars().any(|c| c.is_ascii_digit())
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn is_concrete_key(harness: HarnessId, id: &str) -> bool {
    let Some(rest) = id
        .strip_prefix(harness.as_str())
        .and_then(|rest| rest.strip_prefix(':'))
    else {
        return false;
    };
    let mut chars = rest.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_lowercase()) {
        return false;
    }
    let run: Vec<char> = chars
        .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
        .collect();
    run.windows(2)
        .any(|pair| pair[0] == '-' && pair[1].is_ascii_digit())
}

fn readable_native_name(native: &str) -> String {
    let named = match native.get(..3) {
        Some(head) if head.eq_ignore_ascii_case("gpt") => format!("GPT{}", &native[3..]),
        _ => native.to_owned(),
    };
    let mut out = String::with_capacity(named.len());
    let mut after_dash = false;
    for c in named.chars() {
        out.push(if after_dash && c.is_ascii_lowercase() {
            c.to_ascii_uppercase()
        } else {
            c
        });
        after_dash = c == '-';
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_integrations::{antigravity, claude, codex, opencode, pi};

    fn product() -> ModelOverlay {
        ModelOverlay::new(
            [
                claude::harness(),
                codex::harness(),
                opencode::harness(),
                pi::harness(),
                antigravity::harness(),
            ]
            .iter()
            .map(|harness| {
                let descriptor = harness.descriptor();
                (descriptor.id, descriptor.models)
            })
            .collect(),
        )
    }

    fn live(models: &[(&str, &str, &str)]) -> Vec<AgentModel> {
        models
            .iter()
            .map(|(id, name, native)| model(id, claude::ID, name, Some(native)))
            .collect()
    }

    fn overlay(harness: HarnessId, models: Vec<AgentModel>) -> ModelOverlay {
        let mut overlay = product();
        overlay.set(harness, models);
        overlay
    }

    fn resolve(overlay: &ModelOverlay, id: &str) -> AgentModel {
        resolve_model(overlay, claude::ID, Some(id))
    }

    #[test]
    fn names_a_bundled_model() {
        let model = resolve(&product(), "claude:opus-5");
        assert_eq!(
            (model.id.as_str(), model.name.as_str()),
            ("claude:opus-5", "Claude Opus 5")
        );
    }

    #[test]
    fn retains_a_saved_codex_model_before_its_catalog_loads() {
        let none = product();
        let model = resolve_model(&none, codex::ID, Some("codex:gpt-5.6-sol"));
        assert_eq!(model.id, "codex:gpt-5.6-sol");
        assert_eq!(model.harness, codex::ID);
        assert_eq!(model.name, "GPT-5.6-Sol");
        assert_eq!(model.native_id.as_deref(), Some("gpt-5.6-sol"));

        let default = resolve_model(&none, codex::ID, None);
        assert_eq!((default.id.as_str(), default.name.as_str()), ("", "Codex"));
        let foreign = resolve_model(&none, codex::ID, Some("claude:opus-5"));
        assert_eq!(foreign.id, "");
    }

    #[test]
    fn keeps_saved_claude_versions_distinct_from_a_live_alias() {
        let aliases = overlay(
            claude::ID,
            live(&[
                ("claude:sonnet", "Sonnet 5", "sonnet"),
                ("claude:opus", "Opus 5", "opus"),
            ]),
        );
        assert_eq!(resolve(&aliases, "claude:opus-5").id, "claude:opus-5");
        let saved = resolve(&aliases, "claude:opus-5-5");
        assert_eq!(saved.id, "claude:opus-5-5");
        assert_eq!(saved.native_id.as_deref(), Some("claude-opus-5-5"));

        let relaunch = product();
        let alias = resolve(&relaunch, "claude:opus");
        assert_eq!(alias.id, "claude:opus");
        assert_eq!(alias.native_id.as_deref(), Some("opus"));
    }

    #[test]
    fn keeps_opus_5_5_when_the_live_catalog_drops_it() {
        let dropped = overlay(
            claude::ID,
            live(&[
                ("claude:opus", "Opus", "opus"),
                ("claude:opus-5", "Opus 5", "claude-opus-5"),
                ("claude:sonnet", "Sonnet", "sonnet"),
            ]),
        );
        assert_eq!(resolve(&dropped, "claude:opus-5-5").id, "claude:opus-5-5");
    }

    #[test]
    fn prefers_the_bundled_version_over_a_singleton_fuzzy_match() {
        let single = overlay(
            claude::ID,
            live(&[("claude:opus-5", "Opus 5", "claude-opus-5")]),
        );
        assert_eq!(resolve(&single, "claude:opus-5-5").id, "claude:opus-5-5");
    }

    #[test]
    fn keeps_a_saved_claude_version_missing_from_both_catalogs() {
        let catalog = overlay(
            claude::ID,
            live(&[
                ("claude:sonnet", "Sonnet", "sonnet"),
                ("claude:opus-5", "Opus 5", "claude-opus-5"),
            ]),
        );
        let model = resolve(&catalog, "claude:opus-5-6");
        assert_eq!(model.id, "claude:opus-5-6");
        assert_eq!(model.harness, claude::ID);
        assert_eq!(model.native_id.as_deref(), Some("claude-opus-5-6"));

        let dotted = resolve(&catalog, "claude:opus-4.8");
        assert_eq!(dotted.id, "claude:opus-4.8");
        assert_eq!(dotted.native_id.as_deref(), Some("claude-opus-4-8"));
    }

    #[test]
    fn keeps_a_lone_fuzzy_match_for_a_versioned_id() {
        let catalog = overlay(
            claude::ID,
            live(&[("claude:opus-4-6", "Opus 4.6", "claude-opus-4-6")]),
        );
        assert_eq!(
            resolve(&catalog, "claude-opus-4-6").native_id.as_deref(),
            Some("claude-opus-4-6")
        );
    }

    #[test]
    fn keeps_a_live_opus_5_5_id_across_relaunch() {
        let catalog = overlay(
            claude::ID,
            live(&[("claude:opus-5-5", "Claude Opus 5.5", "claude-opus-5-5")]),
        );
        assert_eq!(
            resolve(&catalog, "claude:opus-5-5").native_id.as_deref(),
            Some("claude-opus-5-5")
        );
        let relaunch = product();
        assert_eq!(resolve(&relaunch, "claude:opus-5-5").id, "claude:opus-5-5");
        assert_eq!(resolve(&relaunch, "claude:opus-5").id, "claude:opus-5");
        assert_eq!(resolve(&relaunch, "claude:opus").id, "claude:opus");
    }

    #[test]
    fn keeps_a_saved_alias_when_discovery_lists_only_versions() {
        let catalog = overlay(
            claude::ID,
            live(&[
                ("claude:opus-5-20260101", "Opus 5", "claude-opus-5-20260101"),
                ("claude:opus-5-5", "Opus 5.5", "claude-opus-5-5"),
            ]),
        );
        let alias = resolve(&catalog, "claude:opus");
        assert_eq!(alias.id, "claude:opus");
        assert_eq!(alias.native_id.as_deref(), Some("opus"));
    }

    #[test]
    fn never_resolves_to_another_harness() {
        let all = product();
        for harness in [claude::ID, codex::ID, opencode::ID, pi::ID, antigravity::ID] {
            let bundled: Vec<AgentModel> = all
                .bundled
                .iter()
                .filter(|model| model.harness == harness)
                .cloned()
                .collect();
            let stale = overlay(harness, bundled.iter().take(1).cloned().collect());
            for model in &bundled {
                let resolved = resolve_model(&stale, harness, Some(&model.id));
                assert_eq!(resolved.harness, harness, "{} → {}", model.id, resolved.id);
            }
        }
    }

    #[test]
    fn starts_on_the_harness_default() {
        let none = product();
        assert_eq!(resolve_model(&none, claude::ID, None).id, "claude:sonnet-5");
        assert_eq!(
            resolve_model(&none, opencode::ID, None).id,
            "opencode:glm-5"
        );
        assert_eq!(resolve_model(&none, pi::ID, None).id, "pi:default");
        assert_eq!(
            resolve_model(&none, pi::ID, None).native_id.as_deref(),
            Some("")
        );

        let discovered = overlay(
            claude::ID,
            live(&[
                ("claude:opus", "Opus", "opus"),
                ("claude:sonnet", "Sonnet", "sonnet"),
            ]),
        );
        assert_eq!(
            resolve_model(&discovered, claude::ID, None).id,
            "claude:sonnet"
        );
        let codex = overlay(
            codex::ID,
            vec![
                model("codex:gpt-5.6", codex::ID, "GPT-5.6", None),
                model("codex:gpt-5.5", codex::ID, "GPT-5.5", None),
            ],
        );
        assert_eq!(resolve_model(&codex, codex::ID, None).id, "codex:gpt-5.6");
        let mut kept = codex.clone();
        kept.set(codex::ID, Vec::new());
        assert_eq!(kept, codex);
    }

    #[test]
    fn a_saved_model_reaches_the_harness_by_its_native_id() {
        let none = product();
        assert_eq!(
            native_model_id(&none, "opencode:openai/fixture-model"),
            "openai/fixture-model"
        );
        assert_eq!(
            native_model_id(&none, "anthropic/claude-sonnet-5"),
            "anthropic/claude-sonnet-5"
        );
        assert_eq!(native_model_id(&none, "codex:gpt-5.6-sol"), "gpt-5.6-sol");
        assert_eq!(native_model_id(&none, "claude:opus-5"), "claude-opus-5");
        assert_eq!(native_model_id(&none, "opencode:glm-5"), "glm-5");
        assert_eq!(native_model_id(&none, "pi:default"), "");
        assert_eq!(native_model_id(&none, "claude:opus-4.8"), "claude-opus-4-8");
        assert_eq!(native_model_id(&none, "claude:sonnet"), "sonnet");
        assert_eq!(native_model_id(&none, ""), "");

        let live = overlay(
            claude::ID,
            live(&[
                ("claude:opus", "Opus", "opus"),
                ("claude:opus-5-5", "Opus 5.5", "opus-5-5"),
            ]),
        );
        assert_eq!(native_model_id(&live, "claude:opus"), "opus");
        assert_eq!(native_model_id(&live, "claude:opus-5-5"), "claude-opus-5-5");
        let opencode = overlay(
            opencode::ID,
            vec![model(
                "opencode:openai/fixture-model",
                opencode::ID,
                "Fixture Model",
                Some("openai/fixture-model"),
            )],
        );
        assert_eq!(
            native_model_id(&opencode, "opencode:openai/fixture-model"),
            "openai/fixture-model"
        );
    }
}
