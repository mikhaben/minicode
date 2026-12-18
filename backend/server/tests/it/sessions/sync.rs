use std::sync::Arc;

use minicode_protocol::sessions::{HostSession, SessionSync, SessionView};
use minicode_sessions::errors::SessionError;
use minicode_sessions::store::SaveEvent;
use minicode_sessions::store::SessionStore;

use super::{Fixture, assistant, changed, fields, next, user};

async fn sync(f: &Fixture, id: &str, base: Option<u64>) -> Result<SessionSync, SessionError> {
    let id = id.to_owned();
    SessionStore::read(&f.store, move |conn| {
        SessionStore::sync(conn, &id, base, SessionView::Full)
    })
    .await
}

async fn saved(f: &Fixture) -> HostSession {
    let value = f.session(
        "s",
        vec![
            user("u", "hi"),
            assistant("a", "one"),
            assistant("b", "two"),
        ],
    );
    f.save(&value, None, fields(), SaveEvent::Changed).await;
    value
}

fn kind(sync: &SessionSync) -> &'static str {
    match sync {
        SessionSync::Unchanged { .. } => "unchanged",
        SessionSync::Snapshot { .. } => "snapshot",
        SessionSync::Delta { .. } => "delta",
        SessionSync::Unknown => "unknown",
    }
}

#[tokio::test]
async fn the_same_revision_is_unchanged() {
    let f = Fixture::new().await;
    saved(&f).await;
    assert_eq!(
        sync(&f, "s", Some(1)).await.unwrap(),
        SessionSync::Unchanged { revision: 1 }
    );
}

#[tokio::test]
async fn no_base_gets_a_snapshot() {
    let f = Fixture::new().await;
    let value = saved(&f).await;
    assert_eq!(
        sync(&f, "s", None).await.unwrap(),
        SessionSync::Snapshot {
            value,
            window: None
        }
    );
}

#[tokio::test]
async fn a_base_ahead_gets_a_snapshot() {
    let f = Fixture::new().await;
    let value = saved(&f).await;
    assert_eq!(
        sync(&f, "s", Some(5)).await.unwrap(),
        SessionSync::Snapshot {
            value,
            window: None
        }
    );
}

#[tokio::test]
async fn a_gap_over_2000_revisions_gets_a_delta() {
    let f = Fixture::new().await;
    let first = saved(&f).await;
    let far = next(&first, |value| value.revision = 2_001);
    f.save(&far, Some(&first), changed(&[]), SaveEvent::Changed)
        .await;
    assert_eq!(kind(&sync(&f, "s", Some(1)).await.unwrap()), "delta");
    let farther = next(&far, |_| {});
    f.save(&farther, Some(&far), changed(&[]), SaveEvent::Changed)
        .await;
    assert_eq!(kind(&sync(&f, "s", Some(1)).await.unwrap()), "delta");
    assert_eq!(kind(&sync(&f, "s", Some(2)).await.unwrap()), "delta");
}

#[tokio::test]
async fn a_delta_over_4_mib_gets_a_snapshot() {
    let f = Fixture::new().await;
    let first = saved(&f).await;
    let large = next(&first, |value| {
        value
            .session
            .blocks
            .push(Arc::new(assistant("big", &"x".repeat(4 * 1024 * 1024))));
    });
    f.save(&large, Some(&first), changed(&["big"]), SaveEvent::Changed)
        .await;
    assert_eq!(
        sync(&f, "s", Some(1)).await.unwrap(),
        SessionSync::Snapshot {
            value: large,
            window: None
        }
    );
}

#[tokio::test]
async fn a_delta_is_cumulative_since_its_base() {
    let f = Fixture::new().await;
    let first = saved(&f).await;
    let second = next(&first, |value| {
        value.session.blocks[1] = Arc::new(assistant("a", "one, edited"));
    });
    f.save(&second, Some(&first), changed(&["a"]), SaveEvent::Changed)
        .await;
    let third = next(&second, |value| {
        value.session.title = "Renamed".to_owned();
        value.session.blocks.remove(2);
        value
            .session
            .blocks
            .insert(0, Arc::new(assistant("c", "new")));
    });
    f.save(&third, Some(&second), changed(&["c"]), SaveEvent::Changed)
        .await;

    let mut fields_only = third.clone();
    fields_only.session.blocks.clear();
    for (base, expected) in [(1, ["c", "a"].as_slice()), (2, ["c"].as_slice())] {
        let SessionSync::Delta {
            base: from,
            value,
            block_ids,
            blocks,
            appends,
        } = sync(&f, "s", Some(base)).await.unwrap()
        else {
            panic!("expected a delta from {base}");
        };
        assert_eq!(from, base);
        assert!(appends.is_empty());
        assert_eq!(value, fields_only);
        let order = ["c", "u", "a"].map(str::to_owned).to_vec();
        assert_eq!(block_ids, Some(order));
        let ids: Vec<&str> = blocks.iter().map(|block| block.id()).collect();
        assert_eq!(ids, expected, "blocks changed after {base}");
        for block in &blocks {
            assert!(third.session.blocks.contains(block));
        }
    }
}

#[tokio::test]
async fn an_unknown_session_is_not_found() {
    let f = Fixture::new().await;
    let error = sync(&f, "missing", None).await.unwrap_err();
    assert!(
        matches!(&error, SessionError::SessionNotFound(id) if id == "missing"),
        "{error:?}"
    );
}

#[tokio::test]
async fn snapshots_and_deltas_fail_naming_a_corrupt_changed_block() {
    let f = Fixture::new().await;
    let first = saved(&f).await;
    let second = next(&first, |value| {
        value.session.blocks[1] = Arc::new(assistant("a", "edited"));
    });
    f.save(&second, Some(&first), changed(&["a"]), SaveEvent::Changed)
        .await;
    f.sql("UPDATE session_blocks SET body = '{\"role\":\"assistant\",\"id\":\"a\"}' WHERE block_id = 'a'").await;
    for base in [None, Some(1)] {
        let error = sync(&f, "s", base).await.unwrap_err();
        let SessionError::Store(minicode_platform::store::StoreError::Decode { what }) = error
        else {
            panic!("expected a decode failure, got {error:?}");
        };
        assert!(what.starts_with("block a of session s: "), "{what}");
    }
}
