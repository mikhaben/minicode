mod calls;
mod endpoint;
mod gateway;
mod handshake;
mod reconnect;
mod server;
mod subscriptions;
mod webview;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use minicode_client::{
    Client, ClientOptions, ConnectionState, FrameObserver, Observed, RawStep, RawSubscription,
};
use minicode_protocol::{AppId, ClientKind};

use crate::support::schema::Schemas;
use server::WAIT;
pub use server::big_text;

#[derive(Clone, Default)]
pub struct SchemaCheck {
    errors: Arc<Mutex<Vec<String>>>,
    reassembled: Arc<AtomicUsize>,
}

impl SchemaCheck {
    pub fn observer(&self) -> FrameObserver {
        let check = self.clone();
        Arc::new(move |frame| {
            let text = match frame {
                Observed::Sent(text) | Observed::Received(text) => text,
                Observed::Reassembled(text) => {
                    check.reassembled.fetch_add(1, Ordering::Relaxed);
                    text
                }
                Observed::SentBinary(_) | Observed::ReceivedBinary(_) => return,
            };
            let value = serde_json::from_str(text).unwrap();
            let errors = Schemas::global().frame_errors(&value);
            check.errors.lock().unwrap().extend(errors);
        })
    }

    pub fn reassembled(&self) -> usize {
        self.reassembled.load(Ordering::Relaxed)
    }

    pub fn assert_clean(&self) {
        let errors = self.errors.lock().unwrap();
        assert!(
            errors.is_empty(),
            "frames broke the schema:\n{}",
            errors.join("\n")
        );
    }
}

pub fn options(check: &SchemaCheck) -> ClientOptions {
    ClientOptions {
        id: "client-tests".to_owned(),
        kind: ClientKind::Cli,
        name: "client tests".to_owned(),
        app: Some(AppId::MINICODE),
        device: None,
        version: None,
        stamp: None,
        grant: None,
        features: Vec::new(),
        observer: Some(check.observer()),
    }
}

pub async fn next(subscription: &mut RawSubscription) -> Option<RawStep> {
    tokio::time::timeout(WAIT, subscription.next())
        .await
        .expect("the subscription went quiet")
}

pub async fn wait_connected(client: &Client) {
    let mut state = client.state();
    tokio::time::timeout(
        WAIT,
        state.wait_for(|state| matches!(state, ConnectionState::Connected { .. })),
    )
    .await
    .expect("the client did not report a connection")
    .unwrap();
}
