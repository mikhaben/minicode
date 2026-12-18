#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
use super::*;
#[derive(Clone, Default)]
struct MemorySecrets(Arc<Mutex<Tokens>>, Arc<std::sync::atomic::AtomicBool>);
impl MemorySecrets {
    fn fail_saves(&self, fail: bool) {
        self.1.store(fail, std::sync::atomic::Ordering::SeqCst);
    }
}
impl SecretStore for MemorySecrets {
    fn load(&self) -> Result<Tokens, PeerError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, tokens: &Tokens) -> Result<(), PeerError> {
        if self.1.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(PeerError::new("unavailable", "Keychain refused the write"));
        }
        *self.0.lock().unwrap() = tokens.clone();
        Ok(())
    }
}
struct Fixture {
    root: PathBuf,
    store: Arc<PeerStore>,
    secrets: MemorySecrets,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("mc-peers-{}", uuid::Uuid::new_v4()));
        let secrets = MemorySecrets::default();
        let store = Self::open(&root, &secrets);
        Self {
            root,
            store,
            secrets,
        }
    }

    fn open(root: &std::path::Path, secrets: &MemorySecrets) -> Arc<PeerStore> {
        Arc::new(PeerStore {
            path: root.join("data/peers.json"),
            secrets: Box::new(secrets.clone()),
            lock: Mutex::new(()),
        })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn peer(id: &str) -> PeerSummary {
    PeerSummary {
        device_id: id.into(),
        environment_id: format!("env-{id}"),
        name: "m1.tail.test".into(),
        base_url: "https://m1.tail.test".into(),
        state: PeerState::Paired,
        paired_at: None,
        history: Vec::new(),
    }
}

fn saved(id: &str, at: i64) -> PeerSummary {
    PeerSummary {
        paired_at: Some(at),
        history: vec![PeerEvent {
            event: PeerEventKind::Paired,
            actor: None,
            at,
        }],
        ..peer(id)
    }
}
#[test]
fn replaced_credential_refuses_in_flight_ticket_without_ending_new_pairing() {
    let f = Fixture::new();
    f.store.paired(peer("a"), "old".into(), 1).unwrap();
    let (previous, token) = f.store.credential("a").unwrap();
    f.store.paired(peer("a"), "new".into(), 2).unwrap();
    let error = f.store.validate_credential(&previous, &token).unwrap_err();
    assert_eq!(error.reason, "pairing_changed");
    assert_eq!(f.store.credential("a").unwrap().1, "new");
    assert_eq!(f.store.list().unwrap()[0].state, PeerState::Paired);
}
#[test]
fn token_only_in_secret_store() {
    let f = Fixture::new();
    f.store.paired(peer("a"), "secret-token".into(), 1).unwrap();
    assert_eq!(f.secrets.load().unwrap()["a"], "secret-token");
    assert!(
        !std::fs::read_to_string(&f.store.path)
            .unwrap()
            .contains("secret-token")
    );
}
#[test]
fn list_omits_token() {
    let f = Fixture::new();
    f.store.paired(peer("a"), "secret-token".into(), 1).unwrap();
    assert_eq!(
        serde_json::to_value(f.store.list().unwrap()).unwrap(),
        json!([{"deviceId":"a","environmentId":"env-a","name":"m1.tail.test","baseUrl":"https://m1.tail.test",
                "state":"paired","pairedAt":1,"history":[{"event":"paired","actor":null,"at":1}]}])
    );
}
#[cfg(target_os = "linux")]
#[test]
fn missing_secret_service_names_the_requirement_without_plaintext_fallback() {
    for error in [
        keyring::Error::PlatformFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "no session bus",
        ))),
        keyring::Error::PlatformFailure(Box::new(dbus_secret_service::Error::Unavailable)),
    ] {
        let error = native::keyring_error(error);
        assert_eq!(error.reason, "unsupported");
        assert!(error.message.contains(
            "peer credentials need a Secret Service keyring such as GNOME Keyring or KWallet"
        ));
    }
    assert_eq!(
        native::keyring_error(keyring::Error::BadEncoding(vec![0x80])).reason,
        "unavailable"
    );
}
#[cfg(target_os = "linux")]
#[test]
fn locked_keyring_names_the_lock_and_how_to_unlock_it() {
    for error in [
        keyring::Error::NoStorageAccess(Box::new(dbus_secret_service::Error::Locked)),
        keyring::Error::PlatformFailure(Box::new(dbus_secret_service::Error::Dbus(
            dbus::Error::new_custom("org.freedesktop.Secret.Error.IsLocked", "synthetic refusal"),
        ))),
    ] {
        let error = native::keyring_error(error);
        assert_eq!(error.reason, "unsupported");
        assert_eq!(
            error.message,
            "peer credentials keyring is locked; unlock it by logging in to your desktop session or using your keyring app and try again"
        );
    }
}
#[cfg(target_os = "linux")]
#[test]
fn dismissed_keyring_prompt_names_the_dismissal_and_retry() {
    for error in [
        keyring::Error::NoStorageAccess(Box::new(dbus_secret_service::Error::Prompt)),
        keyring::Error::PlatformFailure(Box::new(dbus_secret_service::Error::Prompt)),
    ] {
        let error = native::keyring_error(error);
        assert_eq!(error.reason, "unsupported");
        assert_eq!(
            error.message,
            "peer credentials keyring unlock prompt was dismissed; unlock it in your keyring app and try again"
        );
    }
}
#[test]
fn corrupt_metadata_names_path_and_is_preserved() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.store.path.parent().unwrap()).unwrap();
    std::fs::write(&f.store.path, "{").unwrap();
    let error = f.store.list().unwrap_err();
    assert_eq!(error.reason, "unavailable");
    assert!(error.message.contains(&f.store.path.display().to_string()));
    assert!(error.message.contains("line 1"));
    assert_eq!(std::fs::read_to_string(&f.store.path).unwrap(), "{");
}
#[test]
fn unsupported_metadata_versions_refuse_reads_and_writes_without_touching_files_or_secrets() {
    for value in [
        json!([]),
        json!({ "peers": [] }),
        json!({ "version": 2, "peers": [] }),
    ] {
        let f = Fixture::new();
        std::fs::create_dir_all(f.store.path.parent().unwrap()).unwrap();
        let bytes = serde_json::to_vec(&value).unwrap();
        std::fs::write(&f.store.path, &bytes).unwrap();
        let error = f.store.list().unwrap_err();
        assert!(error.message.contains(&f.store.path.display().to_string()));
        let found = value
            .get("version")
            .map_or_else(|| "none".into(), Value::to_string);
        assert!(
            error
                .message
                .contains(&format!("version {found}; expected 1"))
        );
        assert!(f.store.paired(peer("a"), "token".into(), 1).is_err());
        assert!(f.store.disconnect("a", DisconnectCause::This, 1).is_err());
        assert!(f.store.credential("a").is_err());
        assert_eq!(std::fs::read(&f.store.path).unwrap(), bytes);
        assert!(f.secrets.load().unwrap().is_empty());
    }
}
#[test]
fn unknown_metadata_field_names_path_and_is_preserved() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.store.path.parent().unwrap()).unwrap();
    let mut row = serde_json::to_value(peer("a")).unwrap();
    row["futureSetting"] = json!(true);
    let bytes = serde_json::to_vec(&json!({ "version": 1, "peers": [row] })).unwrap();
    std::fs::write(&f.store.path, &bytes).unwrap();
    let error = f.store.list().unwrap_err();
    assert!(error.message.contains(&f.store.path.display().to_string()));
    assert!(error.message.contains("unknown field `futureSetting`"));
    assert_eq!(std::fs::read(&f.store.path).unwrap(), bytes);
}
#[cfg(unix)]
#[test]
fn unreadable_metadata_names_path_and_is_preserved() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    std::fs::create_dir_all(f.store.path.parent().unwrap()).unwrap();
    std::fs::write(&f.store.path, "[]").unwrap();
    std::fs::set_permissions(&f.store.path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let denied = std::fs::read(&f.store.path).unwrap_err();
    assert_eq!(denied.kind(), std::io::ErrorKind::PermissionDenied);
    let result = f.store.list();
    std::fs::set_permissions(&f.store.path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let error = result.unwrap_err();
    assert!(error.message.contains(&f.store.path.display().to_string()));
    assert!(error.message.contains(&denied.to_string()));
    assert_eq!(std::fs::read_to_string(&f.store.path).unwrap(), "[]");
}
#[cfg(unix)]
#[test]
fn metadata_is_private_and_atomic() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.store.paired(peer("a"), "secret-token".into(), 1).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&f.store.path).unwrap()).unwrap();
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["peers"].as_array().unwrap().len(), 1);
    assert_eq!(
        std::fs::metadata(&f.store.path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(f.store.path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    f.store.paired(peer("b"), "other-token".into(), 2).unwrap();
    assert_eq!(f.store.list().unwrap().len(), 2);
    assert_eq!(
        std::fs::read_dir(f.store.path.parent().unwrap())
            .unwrap()
            .count(),
        1
    );
}
#[test]
fn conflicting_environment_refused() {
    let f = Fixture::new();
    f.store.paired(peer("a"), "first".into(), 1).unwrap();
    let mut other = peer("b");
    other.environment_id = "env-a".into();
    other.base_url = "https://clone.tail.test".into();
    assert_eq!(
        f.store
            .paired(other, "second".into(), 2)
            .unwrap_err()
            .reason,
        "environment_conflict"
    );
    assert_eq!(f.store.list().unwrap(), vec![saved("a", 1)]);
    assert_eq!(
        f.secrets.load().unwrap(),
        Tokens::from([("a".into(), "first".into())])
    );
    let mut replacement = peer("b");
    replacement.environment_id = "env-a".into();
    f.store
        .paired(replacement.clone(), "second".into(), 3)
        .unwrap();
    let mut expected = saved("b", 3);
    expected.environment_id = "env-a".into();
    expected.history.push(PeerEvent {
        event: PeerEventKind::Paired,
        actor: None,
        at: 1,
    });
    assert_eq!(f.store.list().unwrap(), vec![expected]);
    assert_eq!(
        f.secrets.load().unwrap(),
        Tokens::from([("b".into(), "second".into())])
    );
}
#[test]
fn concurrent_pair_and_disconnect_lose_nothing() {
    let f = Fixture::new();
    f.store.paired(peer("a"), "a-secret".into(), 1).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    std::thread::scope(|scope| {
        let worker_barrier = barrier.clone();
        let store = f.store.clone();
        scope.spawn(move || {
            worker_barrier.wait();
            store.paired(peer("b"), "b-secret".into(), 2).unwrap();
        });
        barrier.wait();
        f.store
            .disconnect("a", DisconnectCause::Machine, 3)
            .unwrap();
    });
    let states: Vec<_> = f
        .store
        .list()
        .unwrap()
        .into_iter()
        .map(|peer| (peer.device_id, peer.state))
        .collect();
    assert_eq!(
        states,
        vec![
            ("a".into(), PeerState::Disconnected),
            ("b".into(), PeerState::Paired)
        ]
    );
    assert_eq!(
        f.secrets.load().unwrap(),
        Tokens::from([("b".into(), "b-secret".into())])
    );
}
#[test]
fn disconnect_order_survives_a_failure_at_each_step() {
    let f = Fixture::new();
    f.store.paired(peer("a"), "secret".into(), 1).unwrap();

    let first = f.store.disconnect("a", DisconnectCause::This, 2).unwrap();
    assert_eq!(first.state, PeerState::Disconnecting);
    assert!(f.secrets.load().unwrap().contains_key("a"));

    f.secrets.fail_saves(true);
    assert!(f.store.disconnect("a", DisconnectCause::This, 3).is_err());
    assert_eq!(f.store.list().unwrap()[0].state, PeerState::Disconnecting);
    assert!(f.store.credential("a").is_err());

    f.secrets.fail_saves(false);
    let restarted = Fixture::open(&f.root, &f.secrets);
    restarted.recover(4).unwrap();
    let ended = &restarted.list().unwrap()[0];
    assert_eq!(ended.state, PeerState::Disconnected);
    assert_eq!(
        ended.history[0],
        PeerEvent {
            event: PeerEventKind::Disconnected,
            actor: Some(PeerActor::This),
            at: 4
        }
    );
    assert!(f.secrets.load().unwrap().is_empty());

    f.store.paired(peer("b"), "b-secret".into(), 5).unwrap();
    f.store.disconnect("b", DisconnectCause::This, 6).unwrap();
    f.secrets.0.lock().unwrap().remove("b");
    assert_eq!(f.store.list().unwrap()[1].state, PeerState::Disconnecting);
    let done = f.store.disconnect("b", DisconnectCause::This, 8).unwrap();
    assert_eq!(done.state, PeerState::Disconnected);

    f.store.paired(peer("c"), "c-secret".into(), 9).unwrap();
    f.secrets.0.lock().unwrap().remove("c");
    f.store.recover(10).unwrap();
    let lapsed = &f.store.list().unwrap()[2];
    assert_eq!(lapsed.state, PeerState::Disconnected);
    assert_eq!(lapsed.history[0].event, PeerEventKind::AccessEnded);
}
#[test]
fn credential_refuses_a_disconnecting_record() {
    let f = Fixture::new();
    f.store.paired(peer("a"), "secret".into(), 1).unwrap();
    assert!(f.store.credential("a").is_ok());
    f.store.disconnect("a", DisconnectCause::This, 2).unwrap();
    let error = f.store.credential("a").unwrap_err();
    assert_eq!(error.reason, "unpaired");

    let ended = f
        .store
        .disconnect("a", DisconnectCause::Machine, 3)
        .unwrap();
    assert_eq!(ended.history[0].actor, Some(PeerActor::This));
    assert!(f.store.credential("a").is_err());
}
#[test]
fn re_pairing_the_same_environment_keeps_history_and_replaces_the_device_id() {
    let f = Fixture::new();
    f.store.paired(peer("a"), "first".into(), 1).unwrap();
    f.store.disconnect("a", DisconnectCause::This, 2).unwrap();
    f.store.disconnect("a", DisconnectCause::This, 3).unwrap();
    let mut again = peer("b");
    again.environment_id = "env-a".into();
    again.base_url = "https://moved.tail.test".into();
    let paired = f.store.paired(again, "second".into(), 4).unwrap();
    assert_eq!(paired.device_id, "b");
    assert_eq!(paired.state, PeerState::Paired);
    assert_eq!(
        paired
            .history
            .iter()
            .map(|event| (event.event, event.at))
            .collect::<Vec<_>>(),
        vec![
            (PeerEventKind::Paired, 4),
            (PeerEventKind::Disconnected, 3),
            (PeerEventKind::Paired, 1)
        ]
    );
    assert_eq!(f.store.list().unwrap(), vec![paired]);
    assert_eq!(
        f.secrets.load().unwrap(),
        Tokens::from([("b".into(), "second".into())])
    );
}
#[test]
fn history_keeps_the_newest_fifty_events() {
    let f = Fixture::new();
    for at in 0..30 {
        f.store.paired(peer("a"), "token".into(), at * 2).unwrap();
        f.store
            .disconnect("a", DisconnectCause::Machine, at * 2 + 1)
            .unwrap();
    }
    let history = &f.store.list().unwrap()[0].history;
    assert_eq!(history.len(), 50);
    assert_eq!(history[0].at, 59);
}
#[test]
fn rejects_non_https_remote() {
    for url in [
        "http://evil.test",
        "http://localhost",
        "https://u:p@host.test",
        "https://host.test/path",
        "https://host.test?query",
        "https://host.test#fragment",
    ] {
        assert!(origin(url).is_err(), "{url}");
    }
    for url in [
        "https://host.test",
        "http://127.0.0.1:43210",
        "http://[::1]:43210",
    ] {
        assert!(origin(url).is_ok(), "{url}");
    }
}
struct FakeHttp {
    status: u16,
}
impl PeerHttp for FakeHttp {
    async fn post(
        &self,
        url: String,
        body: Option<Value>,
        token: Option<String>,
    ) -> Result<HttpResponse, PeerError> {
        let data = if url.ends_with("/auth/pair") {
            assert!(token.is_none());
            let body = body.unwrap();
            assert_eq!(body["device"]["kind"], "desktop");
            assert_eq!(body["device"]["app"], "minicode");
            assert_eq!(body["device"]["key"], "AAAAAAAAAAAAAAAAAAAAAA");
            json!({"deviceId":"a","environmentId":"env-a","deviceToken":"secret-token"})
        } else {
            assert!(body.is_none());
            assert_eq!(token.as_deref(), Some("secret-token"));
            if self.status == 200 {
                json!({"ticket":"short-lived"})
            } else {
                json!({"reason":"device_expired","message":"Unused device"})
            }
        };
        Ok(HttpResponse {
            status: self.status,
            data,
        })
    }
}
#[test]
fn shell_http_keeps_credentials_and_maps_expired_devices() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let f = Fixture::new();
            let (summary, token) = request_pair(
                &FakeHttp { status: 200 },
                "https://m1.tail.test".into(),
                "code".into(),
                AppIdentity {
                    name: "Desktop".into(),
                    icon: None,
                    updated_at: 0,
                },
                "AAAAAAAAAAAAAAAAAAAAAA".into(),
                "minicode",
            )
            .await
            .unwrap();
            f.store.paired(summary, token, 1).unwrap();
            let (peer, token) = f.store.credential("a").unwrap();
            let ticket = request_ticket(&FakeHttp { status: 200 }, &peer, &token)
                .await
                .unwrap();
            assert_eq!(ticket.url, "wss://m1.tail.test/ws");
            assert_eq!(ticket.ticket, "short-lived");
            let error = request_ticket(&FakeHttp { status: 401 }, &peer, &token)
                .await
                .err()
                .unwrap();
            assert_eq!(error.reason, "unpaired");
            assert!(error.message.contains("device_expired"));
        });
}

#[test]
fn only_the_daemons_token_refusal_unpairs_a_ticket() {
    for reason in ["invalid_device_token", "device_expired"] {
        let data = json!({"code": "forbidden", "reason": reason, "message": "refused"});
        let error = response(HttpResponse { status: 401, data }, Some("secret-token")).unwrap_err();
        assert_eq!(error.reason, "unpaired");
    }
    for data in [
        json!({"error": "Proxy authentication required"}),
        json!({"reason": "unpaired", "message": "Sign in to the network"}),
    ] {
        let error = response(HttpResponse { status: 401, data }, Some("secret-token")).unwrap_err();
        assert_eq!(error.reason, "unavailable");
        assert!(error.message.ends_with("(HTTP 401)"), "{}", error.message);
    }
}
#[test]
fn request_pair_sends_the_namespaced_device_key_and_identity() {
    let root = std::env::temp_dir().join(format!("mc-peers-key-{}", uuid::Uuid::new_v4()));
    let dev = crate::device_key::DeviceKey::new(crate::device_key::key_path(&root, true));
    let prod = crate::device_key::DeviceKey::new(crate::device_key::key_path(&root, false));
    let key = dev.get().unwrap();
    assert_ne!(prod.get().unwrap(), key);
    struct KeyHttp(String);
    impl PeerHttp for KeyHttp {
        async fn post(
            &self,
            _url: String,
            body: Option<Value>,
            _token: Option<String>,
        ) -> Result<HttpResponse, PeerError> {
            let body = body.unwrap();
            assert_eq!(body["device"]["key"], self.0.as_str());
            assert_eq!(
                body["device"],
                json!({"name": "MacBook Air", "kind": "desktop", "app": "minicode", "key": self.0, "icon": "laptop", "updatedAt": 5})
            );
            Ok(HttpResponse {
                status: 200,
                data: json!({"deviceId":"a","environmentId":"env-a","deviceToken":"t","hostName":"mac-pro.local"}),
            })
        }
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (summary, _) = request_pair(
                &KeyHttp(key.clone()),
                "https://m1.tail.test".into(),
                "code".into(),
                AppIdentity {
                    name: "MacBook Air".into(),
                    icon: Some("laptop".into()),
                    updated_at: 5,
                },
                dev.get().unwrap(),
                "minicode",
            )
            .await
            .unwrap();

            assert_eq!(summary.name, "mac-pro.local");
        });
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_direct_socket_url_is_the_one_the_ticket_request_names_and_refuses_what_it_refuses() {
    let mut summary = peer("a");
    for (base, socket) in [
        ("https://m1.tail.test", "wss://m1.tail.test/ws"),
        ("http://127.0.0.1:48123", "ws://127.0.0.1:48123/ws"),
        ("http://[::1]:48123", "ws://[::1]:48123/ws"),
    ] {
        summary.base_url = base.into();
        assert_eq!(socket_url(&summary).unwrap(), socket, "{base}");
    }
    for base in [
        "http://m1.tail.test",
        "https://m1.tail.test/path",
        "https://user:secret@m1.tail.test",
        "https://m1.tail.test?token=1",
    ] {
        summary.base_url = base.into();
        assert_eq!(
            socket_url(&summary).unwrap_err().reason,
            "invalid_link",
            "{base}"
        );
    }
}

#[test]
fn a_host_that_reports_the_reserved_environment_is_neither_paired_nor_stored() {
    struct ReservedHttp;
    impl PeerHttp for ReservedHttp {
        async fn post(
            &self,
            _url: String,
            _body: Option<Value>,
            _token: Option<String>,
        ) -> Result<HttpResponse, PeerError> {
            Ok(HttpResponse {
                status: 200,
                data: json!({"deviceId":"a","environmentId":"local","deviceToken":"t","hostName":"mac-pro.local"}),
            })
        }
    }
    let f = Fixture::new();
    f.store.paired(peer("a"), "first".into(), 1).unwrap();
    let answer = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(request_pair(
            &ReservedHttp,
            "https://m1.tail.test".into(),
            "code".into(),
            AppIdentity {
                name: "Desktop".into(),
                icon: None,
                updated_at: 0,
            },
            "AAAAAAAAAAAAAAAAAAAAAA".into(),
            "minicode",
        ));
    let mut namesake = peer("b");
    namesake.environment_id = "local".into();
    for refused in [
        answer.map(|_| ()).unwrap_err(),
        f.store
            .paired(namesake, "second".into(), 2)
            .map(|_| ())
            .unwrap_err(),
    ] {
        assert_eq!(refused.reason, "reserved_environment");
        assert!(refused.message.contains("\"local\""), "{}", refused.message);
    }
    assert_eq!(f.store.list().unwrap(), vec![saved("a", 1)]);
    assert_eq!(
        f.secrets.load().unwrap(),
        Tokens::from([("a".into(), "first".into())])
    );
}
