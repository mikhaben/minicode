use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, AppContext, Entity, Global};
use minicode_connection::local::{LocalController, LocalHost, LocalPolicy, LocalPorts, ToolSource};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_desktop_service::{
    LifecyclePaths, Namespace, NativeTools, ServiceTools, namespace, paths,
};
use minicode_connection::minicode_peer_store::{
    DeviceKey, PeerStore, dev_namespace, device_key, native_secrets,
};
use minicode_connection::payload::Env;
use minicode_connection::peers::{PeerIdentity, PeerPorts, Peers};
use minicode_launch::REAL_DATA_ENV;
use tokio::runtime::Handle;

#[derive(Clone)]
pub struct MachineServices {
    pub local: Entity<LocalController>,
    pub peers: Entity<Peers>,
    pub machines: Entity<Machines>,
    pub identity: PeerIdentity,
}
impl Global for MachineServices {}

pub const PREVIEW_PRODUCT: &str = "Minicode Native";
pub const RELEASE_PRODUCT: &str = "Minicode";
pub const PRODUCT: &str = match option_env!("MINICODE_PRODUCT") {
    Some(product) => product,
    None => PREVIEW_PRODUCT,
};

pub fn local_host(
    paths: LifecyclePaths,
    exe: &Path,
    env: &Env,
    product: &str,
    tools: ToolSource,
    handle: Handle,
) -> LocalHost {
    LocalHost::new(
        LocalPorts::bundled(paths, exe, product, env, tools),
        LocalPolicy::for_product(product, PREVIEW_PRODUCT, LocalPolicy::InstallOnConnect),
        handle,
    )
}

pub fn real_data_allowed() -> bool {
    !cfg!(debug_assertions) || std::env::var(REAL_DATA_ENV).as_deref() == Ok("1")
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub type Prepared = Result<(LocalHost, PeerPorts), String>;

pub fn prepare(data_root: &Path, handle: &Handle) -> Option<Prepared> {
    if !real_data_allowed() {
        return None;
    }
    let prepared = real_ports(data_root, handle);
    if let Ok((local, _)) = &prepared {
        local.start_ahead();
    }
    Some(prepared)
}

fn real_ports(data_root: &Path, handle: &Handle) -> Prepared {
    let home = env_path("HOME").ok_or("HOME is not set")?;
    let chosen = std::env::var("MINICODE_NAMESPACE").ok();
    let space = Namespace::parse(cfg!(debug_assertions), chosen.as_deref())
        .map_err(|error| error.message)?;
    let data_dir = namespace::data_dir(&home, space);
    let data_home = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        env_path("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"))
    };
    let exe = std::env::current_exe()
        .map_err(|error| format!("Cannot find this app's executable: {error}"))?;
    let local = local_host(
        LifecyclePaths::new(space, data_dir, paths::retired_intent(&data_home)),
        &exe,
        &Env::process(),
        PRODUCT,
        Arc::new(|| Arc::new(NativeTools) as Arc<dyn ServiceTools>),
        handle.clone(),
    );
    let dev =
        dev_namespace(cfg!(debug_assertions), chosen.as_deref()).map_err(|error| error.message)?;
    let service = if dev {
        "com.mikeben.minicode.native.peers-dev"
    } else {
        "com.mikeben.minicode.native.peers"
    };
    let peers = PeerPorts {
        store: PeerStore::new(
            data_root.join(if dev { "peers-dev.json" } else { "peers.json" }),
            native_secrets(service).map_err(|error| error.message)?,
        ),
        key: DeviceKey::new(device_key::key_path(data_root, dev)),
        app: "minicode",
    };
    Ok((local, peers))
}

pub fn start(
    machines: &Entity<Machines>,
    host: LocalHost,
    peers: PeerPorts,
    identity: PeerIdentity,
    handle: Handle,
    cx: &mut App,
) {
    let watched = machines.clone();
    let local = cx.new(|cx| LocalController::new(host, watched, MachineId::local(), cx));
    let watched = machines.clone();
    let peers = cx.new(|cx| Peers::new(peers, watched, handle, cx));
    let services = MachineServices {
        local,
        peers,
        machines: machines.clone(),
        identity,
    };
    crate::settings::app_identity::follow(&services, cx);
    cx.set_global(services);
}

pub fn connect(
    data_root: &Path,
    handle: Handle,
    prepared: Option<Prepared>,
    cx: &mut App,
) -> Result<Option<crate::machine::Machine>, String> {
    if let Some(services) = cx.try_global::<MachineServices>() {
        return Ok(Some(crate::machine::Machine {
            machines: services.machines.clone(),
            id: MachineId::local(),
        }));
    }
    let Some(prepared) = prepared.or_else(|| prepare(data_root, &handle)) else {
        return Ok(None);
    };
    let (local, peers) = prepared?;
    let identity = cx
        .try_global::<crate::settings::runtime::SettingsRuntime>()
        .map(|runtime| {
            crate::settings::app_identity::AppIdentity::load(&runtime.store.borrow()).device(
                if cfg!(target_os = "macos") {
                    "This Mac"
                } else {
                    "This computer"
                },
            )
        })
        .unwrap_or_else(
            || minicode_connection::minicode_protocol::auth::DeviceIdentity {
                name: "Minicode".into(),
                icon: None,
                updated_at: 0,
            },
        );
    let mut options = crate::app::client_options();
    options.device = Some(identity.clone());
    let machines = cx.new(|_| Machines::new(handle.clone(), options));
    start(
        &machines,
        local,
        peers,
        PeerIdentity {
            name: identity.name,
            icon: identity.icon,
            updated_at: identity.updated_at,
        },
        handle,
        cx,
    );
    Ok(Some(crate::machine::Machine {
        machines,
        id: MachineId::local(),
    }))
}

#[cfg(test)]
mod payload;
