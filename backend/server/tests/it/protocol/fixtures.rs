use std::collections::BTreeSet;
use std::path::PathBuf;

use minicode_protocol::frames::hello_protocol;
use minicode_protocol::{
    AppId, ClientFrame, ClientKind, Hello, HelloClient, Namespace, ServerFrame, Welcome,
};
use serde_json::Value;

use crate::support::schema::assert_frame;

const FIXTURES: [&str; 6] = [
    "hello.json",
    "hello_app.json",
    "hello_future_field.json",
    "hello_v2.json",
    "welcome.json",
    "welcome_future_field.json",
];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protocol/gen8")
}

pub fn read(name: &str) -> String {
    std::fs::read_to_string(dir().join(name)).unwrap()
}

fn json(name: &str) -> Value {
    serde_json::from_str(&read(name)).unwrap()
}

pub fn expected_hello() -> Hello {
    Hello {
        protocol: 8,
        client: HelloClient {
            id: "0199b2c4-7e10-7a3d-9c1e-5f8a2b3c4d5e".to_owned(),
            kind: ClientKind::Cli,
            name: "minicode-host".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
        },
        features: vec!["binary".to_owned()],
        grant: None,
        dial: None,
    }
}

fn agent_hello() -> Hello {
    Hello {
        protocol: 8,
        client: HelloClient {
            id: "0199b2c4-7e10-7a3d-9c1e-5f8a2b3c4d5e".to_owned(),
            kind: ClientKind::Agent,
            name: "minicode-cli".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
        },
        features: vec!["binary".to_owned()],
        grant: Some("grant-7f3a".to_owned()),
        dial: None,
    }
}

pub fn expected_welcome() -> Welcome {
    Welcome {
        protocol: 8,
        boot_id: "0199b2c3-0f4a-7c21-b5d6-8e9f0a1b2c3d".to_owned(),
        environment_id: "6f1c2a8e-3b4d-4e5f-9a0b-1c2d3e4f5a6b".to_owned(),
        namespace: Namespace::Dev,
        build: "3f9a0c4e".to_owned(),
        methods: vec!["auth.ticket".to_owned(), "backend.describe".to_owned()],
        topics: vec!["client.requests".to_owned(), "session".to_owned()],
        capabilities: vec!["sessions".to_owned()],
        device: None,
        connection_id: None,
        version: None,
        stamp: None,
        lan: None,
    }
}

#[test]
fn hellos_decode_on_the_server_side() {
    let expected = ClientFrame::Hello(expected_hello());
    let text = read("hello_v2.json");
    assert_eq!(hello_protocol(&text), Some(8));
    let frame: ClientFrame = serde_json::from_str(&text).unwrap();
    assert_eq!(frame, expected);
    assert_frame(&json("hello_v2.json"));
    assert_eq!(
        serde_json::to_value(&expected).unwrap(),
        json("hello_v2.json")
    );
    let ui = ClientFrame::Hello(Hello {
        client: HelloClient {
            kind: ClientKind::Desktop,
            name: "Minicode".to_owned(),
            app: Some(AppId::MINICODE),
            ..expected_hello().client
        },
        ..expected_hello()
    });
    let text = read("hello_app.json");
    assert_eq!(serde_json::from_str::<ClientFrame>(&text).unwrap(), ui);
    assert_frame(&json("hello_app.json"));
    assert_eq!(serde_json::to_value(&ui).unwrap(), json("hello_app.json"));
    let old = ClientFrame::Hello(agent_hello());
    for name in ["hello.json", "hello_future_field.json"] {
        let text = read(name);
        assert_eq!(hello_protocol(&text), Some(8), "{name}");
        let frame: ClientFrame = serde_json::from_str(&text).unwrap();
        assert_eq!(frame, old, "{name}");
    }
}

#[test]
fn welcomes_decode_on_the_client_side() {
    let expected = ServerFrame::Welcome(expected_welcome());
    for name in ["welcome.json", "welcome_future_field.json"] {
        let frame: ServerFrame = serde_json::from_str(&read(name)).unwrap();
        assert_eq!(frame, expected, "{name}");
        assert_frame(&json(name));
    }
    assert_eq!(
        serde_json::to_value(&expected).unwrap(),
        json("welcome.json")
    );
}

#[test]
fn every_fixture_is_checked() {
    let on_disk: BTreeSet<String> = std::fs::read_dir(dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let checked: BTreeSet<String> = FIXTURES.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(on_disk, checked);
}
