use std::time::Duration;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use minicode_protocol::Namespace;
use minicode_runtime::DesktopPresence;

use super::Provider;
use super::oauth::Refresher;

const HEARTBEAT: Duration = Duration::from_secs(60);

pub(crate) async fn run(
    refresher: Refresher,
    namespace: Namespace,
    presence: DesktopPresence,
    stop: CancellationToken,
) {
    let dev = namespace == Namespace::Dev;
    let mut desktops = presence.subscribe();
    loop {
        if dev {
            while *desktops.borrow_and_update() == 0 {
                tokio::select! {
                    () = stop.cancelled() => return,
                    changed = desktops.changed() => {
                        if changed.is_err() {
                            stop.cancelled().await;
                            return;
                        }
                    }
                }
            }
        }
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(HEARTBEAT) => {}
            () = detach(&mut desktops), if dev => continue,
        }
        for provider in Provider::OAUTH {
            if stop.is_cancelled() || (dev && *desktops.borrow() == 0) {
                break;
            }
            refresher.heartbeat_step(provider).await;
        }
    }
}

async fn detach(desktops: &mut watch::Receiver<usize>) {
    loop {
        if desktops.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
        if *desktops.borrow_and_update() == 0 {
            return;
        }
    }
}
