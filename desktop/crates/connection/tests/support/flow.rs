use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_connection::link::{Link, MachineStatus};
use minicode_connection::minicode_client::{ClientOptions, Observed};
use tokio::sync::Notify;
use tokio::time::timeout;

pub const WAIT: Duration = Duration::from_secs(15);

pub struct Sent {
    pub frames: Mutex<Vec<String>>,
    arrived: Notify,
}

pub fn observed(options: ClientOptions) -> (ClientOptions, Arc<Sent>) {
    let sent = Arc::new(Sent {
        frames: Mutex::new(Vec::new()),
        arrived: Notify::new(),
    });
    let log = sent.clone();
    let options = ClientOptions {
        device: None,
        version: None,
        stamp: None,
        observer: Some(Arc::new(move |frame| {
            if let Observed::Sent(text) = frame {
                log.frames
                    .lock()
                    .expect("sent frames")
                    .push(text.to_owned());
                log.arrived.notify_waiters();
            }
        })),
        ..options
    };
    (options, sent)
}

pub async fn until_sent(sent: &Sent, needle: &str) {
    until_frames(sent, "the frame is sent", |frames| {
        frames.iter().any(|frame| frame.contains(needle))
    })
    .await;
}

pub async fn until_frames(sent: &Sent, what: &str, ready: impl Fn(&[String]) -> bool) {
    timeout(WAIT, async {
        loop {
            let arrived = sent.arrived.notified();
            if ready(&sent.frames.lock().expect("sent frames")) {
                return;
            }
            arrived.await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} within {WAIT:?}"));
}

pub async fn until_open(link: &Link) {
    let opened = timeout(WAIT, async {
        let mut seen = link.status();
        while !matches!(seen, MachineStatus::Open { .. }) {
            if let MachineStatus::Failed { reason, message } = &seen {
                panic!("the link failed ({reason}): {message}");
            }
            seen = link.status_changed(&seen).await;
        }
    })
    .await;
    assert!(
        opened.is_ok(),
        "the link did not open within {WAIT:?}; it is {:?}",
        link.status()
    );
}

pub async fn until_failed(link: &Link) -> (String, String) {
    let mut seen = link.status();
    timeout(WAIT, async {
        loop {
            if let MachineStatus::Failed { reason, message } = seen {
                return (reason, message);
            }
            seen = link.status_changed(&seen).await;
        }
    })
    .await
    .expect("the link fails")
}
