use std::path::Path;

use gpui::{App, AppContext, Entity};
use minicode_app_client::accounts::login_provider;
use minicode_connection::accounts::{AccountsSession, MemoryLedger, Scope, Wording};
use minicode_connection::link::MachineStatus;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::ClientOptions;
use minicode_connection::{local_socket_url, minicode_protocol};
use minicode_desktop_service::namespace::{Namespace, data_dir};
use minicode_launch::MockEndpoint;
use minicode_protocol::{AppId, ClientKind};

use crate::readings::{self, Reading};

pub const CLIENT_ID: &str = "minicode-widget";
const NAMESPACE_ENV: &str = "MINICODE_NAMESPACE";
const NOT_RUNNING: &str = "not_running";

const WORDING: Wording = Wording {
    incomplete_secret: "",
    no_destination: "",
    offline: "Minicode isn't running",
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    Connecting,
    Connected,
    Offline(String),
}

pub fn client_id(dump: bool) -> String {
    match (dump, cfg!(debug_assertions)) {
        (true, _) => format!("{CLIENT_ID}-dump-{}", std::process::id()),
        (false, true) => format!("{CLIENT_ID}-dev"),
        (false, false) => CLIENT_ID.to_owned(),
    }
}

fn client_options(id: String) -> ClientOptions {
    ClientOptions {
        id,
        kind: ClientKind::Cli,
        name: "Minicode Widget".to_owned(),
        app: Some(AppId::MINICODE),
        device: None,
        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        stamp: None,
        grant: None,
        features: Vec::new(),
        observer: None,
    }
}

pub fn local_url(home: &Path) -> Result<String, String> {
    let requested = std::env::var(NAMESPACE_ENV).ok();
    let namespace = Namespace::parse(cfg!(debug_assertions), requested.as_deref())
        .map_err(|error| error.message)?;
    Ok(local_socket_url(&data_dir(home, namespace)))
}

pub struct Feed {
    machines: Entity<Machines>,
    session: Entity<AccountsSession>,
}

impl Feed {
    pub fn start(
        mock: Option<&MockEndpoint>,
        client_id: String,
        handle: tokio::runtime::Handle,
        cx: &mut App,
    ) -> Result<Self, String> {
        let (url, ticket) = match mock {
            Some(mock) => (mock.url.clone(), mock.ticket.clone()),
            None => {
                let home = std::env::var("HOME").map_err(|_| {
                    "HOME is not set, so the daemon's socket cannot be found".to_owned()
                })?;
                (local_url(Path::new(&home))?, String::new())
            }
        };
        let machines = cx.new(|cx| {
            let mut machines = Machines::new(handle, client_options(client_id));
            machines.connect_url(MachineId::local(), url, ticket, cx);
            machines
        });
        let session = cx.new(|cx| {
            AccountsSession::new(
                machines.clone(),
                MachineId::local(),
                Scope::Logins {
                    providers: readings::providers(),
                },
                WORDING,
                Box::new(MemoryLedger::default()),
                cx,
            )
        });
        Ok(Self { machines, session })
    }

    pub fn machines(&self) -> &Entity<Machines> {
        &self.machines
    }

    pub fn session(&self) -> &Entity<AccountsSession> {
        &self.session
    }

    pub fn connection(&self, cx: &App) -> Connection {
        match self.machines.read(cx).status(&MachineId::local()) {
            None | Some(MachineStatus::Connecting) => Connection::Connecting,
            Some(MachineStatus::Open { .. }) => Connection::Connected,
            Some(MachineStatus::Reconnecting {
                reason, message, ..
            })
            | Some(MachineStatus::Failed { reason, message }) => {
                Connection::Offline(if reason == NOT_RUNNING {
                    WORDING.offline.to_owned()
                } else {
                    message.clone()
                })
            }
        }
    }

    pub fn readings(&self, cx: &App) -> Vec<Reading> {
        let connected = self.connection(cx) == Connection::Connected;
        let session = self.session.read(cx);
        let now = session.store().now;
        readings::providers()
            .into_iter()
            .filter(|provider| login_provider(*provider).is_some())
            .filter_map(|provider| session.view(provider, cx))
            .flat_map(|view| readings::collect(&view, now, connected))
            .collect()
    }

    pub fn settled(&self, cx: &App) -> bool {
        self.connection(cx) == Connection::Connected
            && self
                .readings(cx)
                .iter()
                .all(|reading| reading.state != readings::ReadState::Reading)
    }
}
