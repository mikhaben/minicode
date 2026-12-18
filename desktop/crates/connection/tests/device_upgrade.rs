mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use minicode_connection::link::{
    ConnectInfo, ConnectInfoSource, CredentialFuture, DeviceCredential, InfoFuture, Link,
};
use minicode_connection::loopback_port;
use support::flow::{WAIT, until_open};
use support::proxy::Proxy;
use support::{MockServer, options, serve, serve_with_device_upgrade};
use tokio::runtime::Handle;
use tokio::time::timeout;

const TOKEN: &str = "synthetic-device-token";
const STALE_TOKEN: &str = "synthetic-stale-token";

struct PairedPeer {
    url: String,
    ticket: String,
    tokens: &'static [&'static str],
    direct_dials: AtomicUsize,
    ticket_dials: AtomicUsize,
}

impl PairedPeer {
    fn new(proxy: &Proxy, server: &MockServer, tokens: &'static [&'static str]) -> Arc<Self> {
        Arc::new(PairedPeer {
            url: proxy.url(),
            ticket: server.ticket.clone(),
            tokens,
            direct_dials: AtomicUsize::new(0),
            ticket_dials: AtomicUsize::new(0),
        })
    }

    fn dials(&self) -> (usize, usize) {
        (
            self.direct_dials.load(Ordering::SeqCst),
            self.ticket_dials.load(Ordering::SeqCst),
        )
    }
}

impl ConnectInfoSource for PairedPeer {
    fn connect_info(&self) -> InfoFuture {
        self.ticket_dials.fetch_add(1, Ordering::SeqCst);
        let info = ConnectInfo {
            url: self.url.clone(),
            ticket: self.ticket.clone(),
        };
        Box::pin(async move { Ok(info) })
    }

    fn device_credential(&self) -> Option<CredentialFuture> {
        let dial = self.direct_dials.fetch_add(1, Ordering::SeqCst);
        let credential = DeviceCredential {
            url: self.url.clone(),
            token: self.tokens[dial.min(self.tokens.len() - 1)].into(),
        };
        Some(Box::pin(async move { Ok(credential) }))
    }
}

async fn reopened_after_a_drop(link: &Link, proxy: &Proxy) {
    let open = link.status();
    proxy.sever().await;
    timeout(WAIT, link.status_changed(&open))
        .await
        .expect("the severed link leaves Open");
    until_open(link).await;
}

mod connection {
    mod device_upgrade {
        use super::super::*;

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_refused_direct_dial_retries_over_a_ticket_and_an_older_daemon_keeps_tickets() {
            let server = serve("demo");
            let proxy = Proxy::start(loopback_port(&server.url).expect("mock port")).await;
            let peer = PairedPeer::new(&proxy, &server, &[TOKEN]);
            let link = Link::spawn(&Handle::current(), peer.clone(), options());
            until_open(&link).await;
            assert_eq!(
                peer.dials(),
                (1, 1),
                "the first dial is direct; its 401 retries over a ticket instead of unpairing"
            );
            reopened_after_a_drop(&link, &proxy).await;
            assert_eq!(
                peer.dials(),
                (1, 2),
                "a welcome without device-upgrade-v1 keeps the link on tickets"
            );
            link.close();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn an_admitted_direct_dial_opens_without_a_ticket_and_the_next_dial_is_direct_again()
        {
            let server = serve_with_device_upgrade("demo", TOKEN);
            let proxy = Proxy::start(loopback_port(&server.url).expect("mock port")).await;
            let peer = PairedPeer::new(&proxy, &server, &[TOKEN]);
            let link = Link::spawn(&Handle::current(), peer.clone(), options());
            until_open(&link).await;
            assert_eq!(
                peer.dials(),
                (1, 0),
                "the admitted direct dial asks for no ticket"
            );
            reopened_after_a_drop(&link, &proxy).await;
            assert_eq!(
                peer.dials(),
                (2, 0),
                "after a direct connection drops, the next dial is direct again"
            );
            link.close();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_ticket_welcome_naming_device_upgrade_sends_the_next_dial_direct() {
            let server = serve_with_device_upgrade("demo", TOKEN);
            let proxy = Proxy::start(loopback_port(&server.url).expect("mock port")).await;
            let peer = PairedPeer::new(&proxy, &server, &[STALE_TOKEN, TOKEN]);
            let link = Link::spawn(&Handle::current(), peer.clone(), options());
            until_open(&link).await;
            assert_eq!(
                peer.dials(),
                (1, 1),
                "a refused direct dial falls back to a ticket"
            );
            reopened_after_a_drop(&link, &proxy).await;
            assert_eq!(
                peer.dials(),
                (2, 1),
                "the ticket welcome named device-upgrade-v1, so the next dial is direct"
            );
            link.close();
        }
    }
}
