use minicode_app_client::rules::session_sync::{
    Applied, ListApplied, Synced, apply_session_list_event, apply_session_sync,
    apply_session_sync_to,
};
use minicode_protocol::sessions::{Block, HostSession, HostSessionSummary, SessionSync};
use serde_json::{Value, json};

fn host(revision: u64, blocks: Value) -> Value {
    json!({
        "projectId": "home", "app": "minibot", "revision": revision, "status": "running",
        "createdAt": 1, "updatedAt": 2,
        "session": {
            "id": "s1", "harness": "claude", "model": "opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Home", "cwd": "/tmp/home", "blocks": blocks
        }
    })
}

fn session(revision: u64, blocks: Value) -> HostSession {
    serde_json::from_value(host(revision, blocks)).expect("host session")
}

fn sync(value: Value) -> SessionSync {
    serde_json::from_value(value).expect("session sync")
}

fn texts(applied: Applied) -> Vec<String> {
    let Applied::Next(next) = applied else {
        panic!("expected a next session")
    };
    next.session
        .blocks
        .iter()
        .map(|block| match &**block {
            Block::User(block) => format!("user:{}", block.text),
            Block::Assistant(block) => format!("bot:{}", block.text),
            other => format!("other:{}", other.id()),
        })
        .collect()
}

fn known() -> HostSession {
    session(
        4,
        json!([
            { "role": "user", "id": "u1", "text": "hi" },
            { "role": "assistant", "id": "a1", "text": "héllo 👋" }
        ]),
    )
}

fn summary(id: &str, title: &str) -> HostSessionSummary {
    serde_json::from_value(json!({
        "id": id, "projectId": "p1", "revision": 1, "status": "idle", "createdAt": 0, "updatedAt": 0,
        "title": title, "harness": "codex", "cwd": "/p", "model": "", "runtimeMode": "supervised",
    }))
    .expect("a valid summary")
}

fn titles(rows: &[HostSessionSummary]) -> Vec<&str> {
    rows.iter().map(|row| row.title.as_str()).collect()
}

mod session_sync {
    use super::*;

    #[test]
    fn an_append_extends_the_block_at_its_utf16_offset() {
        let delta = sync(json!({
            "kind": "delta", "base": 4, "value": host(5, json!([])), "blocks": [],
            "appends": [{ "blockId": "a1", "from": 8, "append": " there" }]
        }));
        assert_eq!(
            texts(apply_session_sync(Some(&known()), delta)),
            ["user:hi", "bot:héllo 👋 there"]
        );
    }

    #[test]
    fn replacements_and_ordered_appends_keep_unchanged_sources_and_the_original_snapshot() {
        let original = known();
        let delta = sync(json!({
            "kind": "delta", "base": 4, "value": host(5, json!([])),
            "blocks": [{"role": "assistant", "id": "a1", "text": "New 👋"}],
            "appends": [
                {"blockId": "a1", "from": 6, "append": " first"},
                {"blockId": "a1", "from": 12, "append": " second"}
            ]
        }));
        let Applied::Next(next) = apply_session_sync(Some(&original), delta) else {
            panic!("valid replacement and UTF-16 appends")
        };
        assert!(std::sync::Arc::ptr_eq(
            &original.session.blocks[0],
            &next.session.blocks[0]
        ));
        assert!(
            matches!(next.session.blocks[1].as_ref(), Block::Assistant(block) if block.text == "New 👋 first second")
        );
        assert!(
            matches!(original.session.blocks[1].as_ref(), Block::Assistant(block) if block.text == "héllo 👋")
        );
    }

    #[test]
    fn a_late_invalid_append_never_publishes_partial_changes() {
        let original = known();
        let delta = sync(json!({
            "kind": "delta", "base": 4, "value": host(5, json!([])), "blocks": [],
            "appends": [
                {"blockId": "a1", "from": 8, "append": " valid"},
                {"blockId": "a1", "from": 8, "append": " stale"}
            ]
        }));
        assert_eq!(
            apply_session_sync(Some(&original), delta),
            Applied::Resubscribe
        );
        assert_eq!(original.revision, 4);
        assert!(
            matches!(original.session.blocks[1].as_ref(), Block::Assistant(block) if block.text == "héllo 👋")
        );
    }

    #[test]
    fn a_tail_append_reuses_the_owned_history_allocation() {
        let mut value = Some(known());
        let storage = value
            .as_ref()
            .expect("known synthetic session")
            .session
            .blocks
            .as_ptr();
        let delta = sync(json!({
            "kind": "delta", "base": 4, "value": host(5, json!([])), "blocks": [],
            "appends": [{"blockId": "a1", "from": 8, "append": " there"}]
        }));
        assert_eq!(apply_session_sync_to(&mut value, delta), Synced::Applied);
        let value = value.expect("updated synthetic session");
        assert!(
            matches!(value.session.blocks[1].as_ref(), Block::Assistant(block) if block.text == "héllo 👋 there")
        );
        assert_eq!(storage, value.session.blocks.as_ptr());
    }

    #[test]
    fn owned_mutation_matches_snapshot_order_replacements_and_failed_appends() {
        let mut value = Some(known());
        let updates = [
            json!({"kind":"delta", "base":4, "value":host(5,json!([])),
                "blocks":[{"id":"a1", "role":"assistant", "text":"Replacement"}],
                "appends":[{"blockId":"a1", "from":11, "append":"!"}]}),
            json!({"kind":"delta", "base":5, "value":host(6,json!([])), "blockIds":["a1", "u1"], "blocks":[]}),
            json!({"kind":"delta", "base":6, "value":host(7,json!([])), "blocks":[],
                "appends":[{"blockId":"a1", "from":12, "append":" good"}, {"blockId":"a1", "from":0, "append":" bad"}]}),
            json!({"kind":"delta", "base":6, "value":host(7,json!([])), "blocks":[],
                "appends":[{"blockId":"u1", "from":2, "append":" wrong-role"}]}),
            json!({"kind":"delta", "base":6, "value":host(7,json!([])), "blocks":[
                {"id":"absent", "role":"assistant", "text":"Ignored without an order change"}],
                "appends":[{"blockId":"absent", "from":31, "append":"!"}]}),
        ];
        for update in updates {
            let expected = apply_session_sync(value.as_ref(), sync(update.clone()));
            let before = value.clone();
            let outcome = apply_session_sync_to(&mut value, sync(update));
            match expected {
                Applied::Next(next) => {
                    assert_eq!(outcome, Synced::Applied);
                    assert_eq!(value.as_ref(), Some(next.as_ref()));
                }
                Applied::Resubscribe => {
                    assert_eq!(outcome, Synced::Resubscribe);
                    assert_eq!(value, before);
                }
            }
        }
    }

    #[test]
    fn an_append_from_a_byte_or_char_offset_resubscribes() {
        for from in [11, 7] {
            let delta = sync(json!({
                "kind": "delta", "base": 4, "value": host(5, json!([])), "blocks": [],
                "appends": [{ "blockId": "a1", "from": from, "append": "!" }]
            }));
            assert_eq!(
                apply_session_sync(Some(&known()), delta),
                Applied::Resubscribe
            );
        }
    }

    #[test]
    fn a_delta_on_another_base_resubscribes() {
        let delta =
            sync(json!({ "kind": "delta", "base": 3, "value": host(5, json!([])), "blocks": [] }));
        assert_eq!(
            apply_session_sync(Some(&known()), delta),
            Applied::Resubscribe
        );
        let delta =
            sync(json!({ "kind": "delta", "base": 4, "value": host(5, json!([])), "blocks": [] }));
        assert_eq!(apply_session_sync(None, delta), Applied::Resubscribe);
    }

    #[test]
    fn changed_blocks_replace_by_id_and_a_new_order_places_them() {
        let delta = sync(json!({
            "kind": "delta", "base": 4, "value": host(5, json!([])),
            "blockIds": ["u1", "a1", "u2"],
            "blocks": [
                { "role": "assistant", "id": "a1", "text": "done" },
                { "role": "user", "id": "u2", "text": "next" }
            ]
        }));
        assert_eq!(
            texts(apply_session_sync(Some(&known()), delta)),
            ["user:hi", "bot:done", "user:next"]
        );
    }

    #[test]
    fn an_order_naming_an_unknown_block_resubscribes() {
        let delta = sync(json!({
            "kind": "delta", "base": 4, "value": host(5, json!([])), "blockIds": ["u1", "missing"], "blocks": []
        }));
        assert_eq!(
            apply_session_sync(Some(&known()), delta),
            Applied::Resubscribe
        );
    }

    #[test]
    fn unchanged_keeps_the_known_session_only_at_its_revision() {
        let unchanged = sync(json!({ "kind": "unchanged", "revision": 4 }));
        assert_eq!(
            texts(apply_session_sync(Some(&known()), unchanged)),
            ["user:hi", "bot:héllo 👋"]
        );
        let stale = sync(json!({ "kind": "unchanged", "revision": 9 }));
        assert_eq!(
            apply_session_sync(Some(&known()), stale),
            Applied::Resubscribe
        );
    }

    #[test]
    fn list_events_upsert_in_place_append_new_rows_and_remove() {
        let mut rows = vec![summary("a", "A"), summary("b", "B")];
        let upsert = |row: HostSessionSummary| {
            serde_json::from_value(json!({ "kind": "upsert", "session": row })).expect("event")
        };
        assert_eq!(
            apply_session_list_event(&mut rows, upsert(summary("a", "A2"))),
            ListApplied::Applied
        );
        apply_session_list_event(&mut rows, upsert(summary("c", "C")));
        assert_eq!(titles(&rows), ["A2", "B", "C"]);
        let remove =
            serde_json::from_value(json!({ "kind": "remove", "sessionId": "b" })).expect("event");
        apply_session_list_event(&mut rows, remove);
        assert_eq!(titles(&rows), ["A2", "C"]);
        let unknown = serde_json::from_value(json!({ "kind": "renamed" })).expect("event");
        assert_eq!(
            apply_session_list_event(&mut rows, unknown),
            ListApplied::Resubscribe
        );
    }
}
