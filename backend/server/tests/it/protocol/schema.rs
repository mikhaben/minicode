use std::path::Path;

use minicode_protocol::schema::{MethodSpec, RequestSpec, TopicSpec};
use minicode_protocol::schema::{document_from, render};
use minicode_protocol::{Attrs, ClientRequestKind, Method, Topic, TopicKind};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::support::schema::{SchemaRef, Schemas};

fn shrinking_rewrite(checked_in: &str, rendered: &str) -> Option<String> {
    let old: Value = serde_json::from_str(checked_in).ok()?;
    let new: Value = serde_json::from_str(rendered).ok()?;
    if old["protocol"] != new["protocol"] {
        return None;
    }
    let problems = super::freeze::shrinkage(&old, &new);
    (!problems.is_empty()).then(|| {
        format!(
            "the schema shrank within generation {}; bump PROTOCOL_GENERATION and add gen{}-schema.json (D286):\n{}",
            new["protocol"],
            new["protocol"].as_u64().unwrap_or(0) + 1,
            problems.join("\n")
        )
    })
}

#[test]
fn snapshot_is_current() {
    let actual = render(&minicode_host::api_document());
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("schema/protocol.schema.json");
    if std::env::var_os("MINICODE_UPDATE_SCHEMA").is_some_and(|value| value == "1") {
        if let Ok(checked_in) = std::fs::read_to_string(&path)
            && let Some(refusal) = shrinking_rewrite(&checked_in, &actual)
        {
            panic!("{refusal}");
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "cannot read {}: {error}; run `MINICODE_UPDATE_SCHEMA=1 cargo nextest run --workspace --locked -E 'test(=protocol::schema::snapshot_is_current)'`",
            path.display()
        )
    });
    assert!(
        expected == actual,
        "{} is stale; run `MINICODE_UPDATE_SCHEMA=1 cargo nextest run --workspace --locked -E 'test(=protocol::schema::snapshot_is_current)'` and review the diff",
        path.display()
    );
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProbeParams {
    session_id: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProbeResult {
    revision: u64,
}

struct ProbeMethod;
impl Method for ProbeMethod {
    const NAME: &'static str = "probe.run";
    const ATTRS: Attrs = Attrs {
        webview: true,
        remote: false,
        command: true,
    };
    type Params = ProbeParams;
    type Result = ProbeResult;
}

struct ProbeTopic;
impl Topic for ProbeTopic {
    const NAME: &'static str = "probe";
    const KIND: TopicKind = TopicKind::Delta;
    const ATTRS: Attrs = Attrs {
        webview: true,
        remote: true,
        command: false,
    };
    type Params = ProbeParams;
    type Snapshot = Vec<ProbeResult>;
    type Event = ProbeResult;
}

struct ProbeRequest;
impl ClientRequestKind for ProbeRequest {
    const NAME: &'static str = "ui.probe";
    type Params = ProbeParams;
    type Result = bool;
}

#[test]
fn registered_names_reach_the_tables_and_validate_payloads() {
    let document = document_from(
        &[MethodSpec::of::<ProbeMethod>()],
        &[TopicSpec::of::<ProbeTopic>()],
        &[RequestSpec::of::<ProbeRequest>()],
    );
    assert_eq!(
        document["methods"]["probe.run"]["attrs"],
        json!({ "webview": true, "remote": false, "command": true })
    );
    assert_eq!(document["topics"]["probe"]["kind"], "delta");
    assert_eq!(
        document["topics"]["probe"]["attrs"],
        json!({ "webview": true, "remote": true, "command": false })
    );
    assert!(document["$defs"]["ProbeParams"].is_object());

    let schemas = Schemas::new(document);
    let params = json!({ "sessionId": "s1" });
    let result = json!({ "revision": 3 });
    for (target, good) in [
        (SchemaRef::MethodParams("probe.run"), &params),
        (SchemaRef::MethodResult("probe.run"), &result),
        (SchemaRef::TopicSnapshot("probe"), &json!([result])),
        (SchemaRef::TopicEvent("probe"), &result),
        (SchemaRef::RequestParams("ui.probe"), &params),
        (SchemaRef::RequestResult("ui.probe"), &json!(true)),
    ] {
        assert_eq!(schemas.payload_errors(target, good), Vec::<String>::new());
    }
    let errors = schemas.payload_errors(
        SchemaRef::MethodResult("probe.run"),
        &json!({ "revision": "three" }),
    );
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with("at \"/revision\""), "{errors:?}");
    assert!(
        !schemas
            .payload_errors(SchemaRef::MethodParams("probe.run"), &json!({}))
            .is_empty()
    );
}

#[test]
fn a_rewrite_that_removes_an_addition_within_the_generation_is_refused() {
    let checked_in = render(&minicode_host::api_document());
    let mut shrunk: Value = serde_json::from_str(&checked_in).unwrap();
    shrunk["$defs"]["SessionCancelParams"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("agents");
    let refusal = shrinking_rewrite(&checked_in, &shrunk.to_string()).expect("refused");
    assert!(
        refusal.contains("sessions.cancel.params.agents was removed"),
        "{refusal}"
    );
    assert!(refusal.contains("D286"), "{refusal}");
    let mut grown: Value = serde_json::from_str(&checked_in).unwrap();
    grown["$defs"]["SessionCancelParams"]["properties"]["extra"] =
        json!({"type": ["boolean", "null"]});
    assert_eq!(shrinking_rewrite(&checked_in, &grown.to_string()), None);
    let mut bumped = shrunk.clone();
    bumped["protocol"] = json!(shrunk["protocol"].as_u64().unwrap() + 1);
    assert_eq!(shrinking_rewrite(&checked_in, &bumped.to_string()), None);
}
