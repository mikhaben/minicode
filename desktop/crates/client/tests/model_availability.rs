use std::collections::BTreeMap;

use minicode_app_client::rules::model_availability::{
    BoundFacts, Input, Selection, resolve_model_availability,
};
use minicode_app_client::rules::models::{CatalogPhase, ModelCatalogState};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::HostModelCatalog;
use serde_json::{Value, json};

const CLAUDE: HarnessId = HarnessId::new("claude");
const MISSING: &str = "This CLI is unavailable on this machine.";

fn catalog(models: Value, errors: Value) -> HostModelCatalog {
    serde_json::from_value(json!({"models": models, "errors": errors})).expect("a catalog")
}

fn one_model() -> Value {
    json!({"claude": [{"id": "claude:opus", "harness": "claude", "name": "Opus", "settings": []}]})
}

fn blocked(message: &str, action: &str) -> Value {
    json!({"kind": "blocked",
        "failure": {"harness": "claude", "message": message, "action": action}})
}

fn states() -> Vec<(&'static str, ModelCatalogState, Value, Value)> {
    let idle = ModelCatalogState::default();
    let read = |catalog: HostModelCatalog| idle.read(CLAUDE, &catalog).expect("a read catalog");
    let ready = read(catalog(one_model(), json!({})));
    let waiting = json!({"kind": "waiting"});
    let bound = json!({"kind": "bound"});
    vec![
        ("idle", idle.clone(), waiting.clone(), waiting.clone()),
        (
            "loading",
            idle.loading(CLAUDE).expect("a loading catalog"),
            waiting.clone(),
            waiting.clone(),
        ),
        (
            "reloading over kept models",
            ready
                .publish(CLAUDE, CatalogPhase::Loading, None)
                .expect("a reloading catalog"),
            waiting.clone(),
            waiting,
        ),
        (
            "ready",
            ready.clone(),
            bound.clone(),
            blocked(MISSING, "signIn"),
        ),
        (
            "ready with no models offered",
            read(catalog(json!({"claude": []}), json!({}))),
            bound,
            blocked(MISSING, "signIn"),
        ),
        (
            "harness missing from the machine",
            read(catalog(json!({}), json!({}))),
            blocked(MISSING, "retry"),
            blocked(MISSING, "signIn"),
        ),
        (
            "catalog error over kept models",
            ready
                .read(
                    CLAUDE,
                    &catalog(json!({}), json!({"claude": "CLI crashed"})),
                )
                .expect("a failed catalog"),
            blocked("CLI crashed", "retry"),
            blocked("CLI crashed", "signIn"),
        ),
        (
            "read failed",
            idle.request_failed(CLAUDE, "The daemon closed the connection")
                .expect("a failed read"),
            blocked("The daemon closed the connection", "retry"),
            blocked("The daemon closed the connection", "signIn"),
        ),
        (
            "catalog error before read error",
            ModelCatalogState {
                read_errors: BTreeMap::from([(CLAUDE, "read".to_owned())]),
                ..read(catalog(json!({}), json!({"claude": "catalog"})))
            },
            blocked("catalog", "retry"),
            blocked("catalog", "signIn"),
        ),
    ]
}

#[test]
fn a_bound_sessions_decision_is_the_same_with_and_without_copying_the_catalog() {
    for (name, state, signed_in, signed_out) in states() {
        for (auth_required, can_sign_in, expected) in [
            (false, false, &signed_in),
            (false, true, &signed_in),
            (true, true, &signed_out),
        ] {
            let facts = BoundFacts {
                auth_required,
                can_sign_in,
                ..BoundFacts::of_state(&state, CLAUDE)
            };
            let borrowed = serde_json::to_value(facts.decide()).expect("a decision");
            let mut input = Input::from_state(&state, Selection::Bound { harness: CLAUDE });
            input.auth_required = auth_required.then_some(CLAUDE).into_iter().collect();
            input.sign_in = can_sign_in.then_some(CLAUDE).into_iter().collect();
            let copied = serde_json::to_value(resolve_model_availability(&input).selection)
                .expect("a decision");
            let case = format!("{name}, auth {auth_required}, sign-in {can_sign_in}");
            assert_eq!(&borrowed, expected, "{case}");
            assert_eq!(copied, borrowed, "{case}");
        }
    }
}

#[test]
fn a_signed_out_harness_this_app_cannot_sign_in_offers_retry() {
    let state = ModelCatalogState::default()
        .read(CLAUDE, &catalog(json!({}), json!({"claude": "Sign in"})))
        .expect("a failed catalog");
    let facts = BoundFacts {
        auth_required: true,
        ..BoundFacts::of_state(&state, CLAUDE)
    };
    assert_eq!(
        serde_json::to_value(facts.decide()).expect("a decision"),
        blocked("Sign in", "retry")
    );
}
