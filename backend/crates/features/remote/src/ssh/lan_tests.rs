use super::lan::LocalHost;
use super::*;
use minicode_protocol::backend::{BackendDescription, Platform};

fn described(platform: &str, local: Option<&str>, host: &str) -> BackendDescription {
    let mut value = serde_json::json!({
        "environmentId": "env-1",
        "bootId": "boot",
        "build": "test",
        "namespace": "dev",
        "platform": platform,
        "arch": "aarch64",
        "capabilities": [],
        "homeDir": "/unused",
        "defaultCwd": "/unused",
        "hostName": host,
    });
    if let Some(local) = local {
        value["localHostName"] = local.into();
    }
    serde_json::from_value(value).unwrap()
}

#[test]
fn a_local_name_is_one_bonjour_label_from_a_mac_or_nothing() {
    let learned = |platform: &str, local: Option<&str>, host: &str| {
        LocalHost::of(&described(platform, local, host)).map(|host| host.as_str().to_owned())
    };
    assert_eq!(
        learned("darwin", Some("desk-mac.local"), "other.local").as_deref(),
        Some("desk-mac.local")
    );
    assert_eq!(
        learned("darwin", None, "Desk-Mac.local").as_deref(),
        Some("desk-mac.local")
    );
    assert_eq!(learned("linux", Some("desk.local"), "desk.local"), None);
    assert_eq!(
        described("darwin", None, "x").platform,
        Platform::Darwin,
        "the fixture names a Mac"
    );
    for refused in [
        "",
        ".local",
        "desk",
        "desk.example.com",
        "192.168.1.20",
        "a.b.local",
        "-oProxyCommand.local",
        "desk-.local",
        "desk mac.local",
        "desk;id.local",
        "$(id).local",
        "%h.local",
        "desk.local.",
        "desk.local\n",
    ] {
        assert_eq!(
            learned("darwin", Some(refused), refused),
            None,
            "{refused:?}"
        );
    }
}

#[test]
fn a_local_dial_keeps_the_saved_target_and_never_trusts_or_asks() {
    let target = validate_target("user@box.tail.example", Some(2222)).unwrap();
    let host = LocalHost::parse("desk-mac.local").unwrap();
    let args = ssh_args(
        &target,
        Prompting::Nobody,
        Mux::Local(&host),
        Some(&bridge_command()),
    );
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.into_string().unwrap())
        .collect();
    let first = |key: &str| {
        args.iter()
            .find_map(|arg| arg.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("{key} is not set: {args:?}"))
    };
    for (key, value) in [
        ("ConnectTimeout", "3"),
        ("StrictHostKeyChecking", "yes"),
        ("VerifyHostKeyDNS", "no"),
        ("UpdateHostKeys", "no"),
        ("NoHostAuthenticationForLocalhost", "no"),
        ("BatchMode", "yes"),
        ("ControlPath", "none"),
        ("ProxyCommand", "/usr/bin/nc -G 3 desk-mac.local %p"),
    ] {
        assert_eq!(first(key), value);
    }
    assert!(
        !args
            .iter()
            .any(|arg| arg.starts_with("Hostname=") || arg.starts_with("HostKeyAlias=")),
        "{args:?}"
    );
    assert_eq!(
        args[args.len() - 5..],
        [
            "-p".to_owned(),
            "2222".to_owned(),
            "--".to_owned(),
            "user@box.tail.example".to_owned(),
            bridge_command(),
        ]
    );
}

#[test]
fn a_configured_route_or_an_unread_one_stays_on_the_saved_address() {
    let host = LocalHost::parse("desk-mac.local").unwrap();
    for (config, replaced) in [
        ("user me\nhostname 100.64.0.7\nport 22\n", true),
        ("hostname box\nproxycommand none\nproxyjump none\n", true),
        ("hostname box\nproxyjump me@bastion:22\n", false),
        ("hostname box\nproxycommand ssh -W [%h]:%p hop\n", false),
        ("hostname box\nbindaddress 100.64.0.2\n", false),
        ("hostname box\nbindinterface utun4\n", false),
        ("hostname Desk-Mac.local\n", false),
        ("port 22\n", false),
        ("", false),
    ] {
        assert_eq!(host.may_replace(config.as_bytes()), replaced, "{config:?}");
    }
}
