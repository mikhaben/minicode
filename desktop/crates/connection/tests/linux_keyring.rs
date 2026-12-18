#![cfg(target_os = "linux")]

use std::collections::BTreeMap;

use minicode_peer_store::{PeerError, native_secrets};

const SERVICE: &str = "minicode-linux-runtime-check";
const NEEDS_KEYRING: &str =
    "peer credentials need a Secret Service keyring such as GNOME Keyring or KWallet: ";

fn on_the_private_bus() {
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let check = std::env::var("MINICODE_RUNTIME_CHECK_BUS").ok();
    assert!(
        bus.is_some() && bus == check,
        "refusing to reach a Secret Service: DBUS_SESSION_BUS_ADDRESS is {bus:?}, and only linux-runtime.sh's private bus, named by MINICODE_RUNTIME_CHECK_BUS ({check:?}), may be used"
    );
}

fn synthetic() -> BTreeMap<String, String> {
    BTreeMap::from([("device-synthetic".to_owned(), "token-synthetic".to_owned())])
}

fn refusal(result: Result<(), PeerError>) -> (String, String) {
    let error = result.expect_err("the store refused nothing");
    (error.reason, error.message)
}

#[test]
#[ignore = "desktop/scripts/docker/linux-runtime.sh runs it against gnome-keyring on a private session bus"]
fn the_secret_service_store_saves_reloads_and_removes_a_credential() -> Result<(), PeerError> {
    on_the_private_bus();
    native_secrets(SERVICE)?.save(&synthetic())?;
    assert_eq!(native_secrets(SERVICE)?.load()?, synthetic());
    native_secrets(SERVICE)?.save(&BTreeMap::new())?;
    assert_eq!(native_secrets(SERVICE)?.load()?, BTreeMap::new());
    Ok(())
}

#[test]
#[ignore = "desktop/scripts/docker/linux-runtime.sh runs it with the private keyring's login collection locked"]
fn a_locked_keyring_refuses_to_save_and_names_the_keyring_it_needs() {
    on_the_private_bus();
    let (reason, message) =
        refusal(native_secrets(SERVICE).and_then(|store| store.save(&synthetic())));
    assert_eq!(reason, "unsupported", "{message}");
    assert_eq!(
        message,
        "peer credentials keyring is locked; unlock it by logging in to your desktop session or using your keyring app and try again"
    );
}

#[test]
#[ignore = "desktop/scripts/docker/linux-runtime.sh runs it on a private session bus without a Secret Service"]
fn without_a_secret_service_the_store_refuses_and_names_the_keyring_it_needs() {
    on_the_private_bus();
    let (reason, message) =
        refusal(native_secrets(SERVICE).and_then(|store| store.save(&synthetic())));
    assert_eq!(reason, "unsupported", "{message}");
    assert!(message.starts_with(NEEDS_KEYRING), "{message}");
}
