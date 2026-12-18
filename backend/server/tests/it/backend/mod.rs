mod describe;
mod documents;
mod permissions;
mod presentation;
mod requests;
mod reserve;
mod status;

use std::path::PathBuf;

use minicode_client::{ClientOptions, Endpoint, Step};
use minicode_protocol::{AppId, ClientKind, Topic};
use serde::Serialize;

use crate::support::daemon::{TestClient, TestSubscription};

pub async fn connect(socket: PathBuf, id: &str, kind: ClientKind) -> TestClient {
    TestClient::connect(
        Endpoint::Socket(socket),
        ClientOptions {
            id: id.to_owned(),
            kind,
            name: format!("backend test {id}"),
            app: kind.states_app().then_some(AppId::MINICODE),
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: crate::support::duties(kind),
            observer: None,
        },
    )
    .await
    .unwrap()
}

pub async fn snapshot<T: Topic>(subscription: &mut TestSubscription<T>) -> (T::Snapshot, String)
where
    T::Snapshot: Serialize,
    T::Event: Serialize,
{
    match subscription.next().await {
        Step::Snapshot { data, cursor } => (data, cursor),
        Step::Event { cursor, .. } => panic!("{} began with an event at {cursor}", T::NAME),
        Step::Bytes { .. } | Step::Replay { .. } => panic!("{} sent bytes", T::NAME),
        Step::End { reason, .. } => panic!("{} ended {reason:?}", T::NAME),
    }
}

pub async fn event<T: Topic>(subscription: &mut TestSubscription<T>) -> (T::Event, String)
where
    T::Snapshot: Serialize,
    T::Event: Serialize,
{
    match subscription.next().await {
        Step::Event { data, cursor } => (data, cursor),
        Step::Snapshot { cursor, .. } => panic!("{} sent another snapshot at {cursor}", T::NAME),
        Step::Bytes { .. } | Step::Replay { .. } => panic!("{} sent bytes", T::NAME),
        Step::End { reason, .. } => panic!("{} ended {reason:?}", T::NAME),
    }
}
