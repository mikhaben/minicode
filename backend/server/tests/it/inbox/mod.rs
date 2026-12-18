mod projects;

use minicode_client::Step;
use minicode_protocol::inbox::{
    InboxSeenEntry, InboxSeenMark, InboxSeenMarkParams, InboxTopic, InboxTopicParams,
};

use crate::support::daemon::{Daemon, DaemonOptions};

#[tokio::test(flavor = "multi_thread")]
async fn inbox_sends_the_snapshot_then_a_seen_mark() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let mut inbox = client
        .subscribe::<InboxTopic>(InboxTopicParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = inbox.next().await else {
        panic!("the inbox topic opened with something else than a snapshot");
    };
    assert!(!data.seen.items.contains_key("github:a"), "{data:?}");
    client
        .call::<InboxSeenMark>(InboxSeenMarkParams {
            entries: vec![InboxSeenEntry {
                key: "github:a".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            }],
        })
        .await
        .unwrap();
    loop {
        let Step::Event { data, .. } = inbox.next().await else {
            panic!("the inbox topic went on with something else than an event");
        };
        if data.seen.items.contains_key("github:a") {
            break;
        }
    }
}
