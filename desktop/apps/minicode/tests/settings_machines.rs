use gpui::{AppContext, TestAppContext};
use minicode_connection::minicode_protocol::auth::PairingCreated;
use minicode_connection::minicode_protocol::backend::ClientReply;
use minicode_connection::minicode_protocol::remote::{PromptKind, SshPromptParams};
use minicode_native::settings::machines::parse_port;
use minicode_native::settings::pair_device::PairDevice;
use minicode_native::settings::ssh_prompts::SshQuestion;

#[gpui::test]
fn minicode_reuses_its_machine_services_and_rejects_invalid_pairing_before_io(
    cx: &mut TestAppContext,
) {
    use minicode_connection::fake_service::FakeService;
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore};
    use minicode_connection::peers::{PeerIdentity, PeerPorts};
    use minicode_native::machine::Machine;
    use minicode_native::machine_services::start;
    let root = tempfile::tempdir().expect("isolated machine data");
    let runtime = minicode_connection::runtime().expect("connection runtime");
    let service = FakeService::default();
    let local = minicode_connection::local::LocalHost::new(
        service.ports(root.path(), true, false),
        minicode_connection::local::LocalPolicy::InstallOnConnect,
        runtime.handle().clone(),
    );
    let peers = PeerPorts {
        store: PeerStore::new(
            root.path().join("peers.json"),
            Box::new(MemorySecrets::default()),
        ),
        key: DeviceKey::new(root.path().join("device-key")),
        app: "minicode",
    };
    let machines = cx.new(|_| {
        Machines::new(
            runtime.handle().clone(),
            minicode_native::app::client_options(),
        )
    });
    cx.update(|cx| {
        minicode_native::settings::appearance::Preferences::default().apply(cx);
        start(
            &machines,
            local,
            peers,
            PeerIdentity {
                name: "Synthetic Minicode".into(),
                icon: None,
                updated_at: 0,
            },
            runtime.handle().clone(),
            cx,
        );
    });
    let reused = cx
        .update(|cx| {
            minicode_native::machine_services::connect(
                root.path(),
                runtime.handle().clone(),
                None,
                cx,
            )
        })
        .expect("reuse injected ports")
        .expect("existing machine");
    assert_eq!(reused.machines.entity_id(), machines.entity_id());
    let target = Machine {
        machines,
        id: MachineId::local(),
    };
    let page = cx.new(|cx| minicode_native::settings::machines::MachinesPage::new(target, cx));
    page.update(cx, |page, cx| {
        page.link
            .update(cx, |field, cx| field.set_text("not a pairing link", cx));
        page.pair_peer(cx);
    });
    assert_eq!(
        page.read_with(cx, |page, _| page.error.clone()).as_deref(),
        Some("Enter a valid host pairing link")
    );
    assert!(
        service
            .calls()
            .iter()
            .all(|call| !call.contains("launchctl") && !call.contains("systemctl"))
    );
}

#[test]
fn the_pairing_code_expires_at_its_daemon_deadline() {
    let code = PairingCreated {
        code: "123456".into(),
        expires_at: 301_000,
        link: "https://synthetic.invalid".into(),
        qr: None,
    };
    assert!(!PairDevice::expired_at(&code, 300_999));
    assert!(PairDevice::expired_at(&code, 301_000));
}

#[test]
fn an_ssh_host_key_answer_names_the_original_client_request() {
    let question = SshQuestion {
        request_id: "request-1".into(),
        params: SshPromptParams {
            job_id: "job-1".into(),
            kind: PromptKind::HostKey,
            text: "Trust host?".into(),
            machine_id: None,
            relay: None,
        },
    };
    assert!(question.answer("maybe".into()).is_err());
    let response = question.answer("yes".into()).expect("valid answer");
    assert_eq!(response.request_id, "request-1");
    assert_eq!(
        response.reply,
        ClientReply::Result(serde_json::json!({ "answer": "yes" }))
    );
}

#[test]
fn ssh_ports_reject_zero_and_overflow_before_starting_a_setup() {
    assert_eq!(parse_port(""), Ok(None));
    assert_eq!(parse_port(" 2222 "), Ok(Some(2222)));
    assert!(parse_port("0").is_err());
    assert!(parse_port("65536").is_err());
}

#[test]
fn the_hello_carries_this_builds_version_and_commit() {
    let sent = minicode_native::app::client_options();
    assert_eq!(sent.version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert!(sent.stamp.is_some(), "a checkout build carries its commit");
    assert_eq!(
        sent.device, None,
        "native Minicode keeps no device identity yet"
    );
}
