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

pub const MINIBOT_APP: &str = "minibot";

pub struct MachineServices {
    pub local: Entity<LocalController>,
    pub peers: Entity<Peers>,
    pub identity: PeerIdentity,
}

impl Global for MachineServices {}

pub const PREVIEW_PRODUCT: &str = "Mini Native";
pub const RELEASE_PRODUCT: &str = "Mini";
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
        LocalPolicy::for_product(product, PREVIEW_PRODUCT, LocalPolicy::ProbeFirst),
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

pub fn real_ports(data_root: &Path, handle: &Handle) -> Result<(LocalHost, PeerPorts), String> {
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
        "com.mikeben.minibot.native.peers-dev"
    } else {
        "com.mikeben.minibot.native.peers"
    };
    let peers = PeerPorts {
        store: PeerStore::new(
            data_root.join(if dev { "peers-dev.json" } else { "peers.json" }),
            native_secrets(service).map_err(|error| error.message)?,
        ),
        key: DeviceKey::new(device_key::key_path(data_root, dev)),
        app: MINIBOT_APP,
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
    cx.set_global(MachineServices {
        local,
        peers,
        identity,
    });
}

#[cfg(test)]
mod payload;
