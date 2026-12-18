use super::*;
use crate::records::Credential;
use rusqlite::OptionalExtension;

#[test]
fn parking_a_replacement_then_the_original_secret_preserves_original_quarantine() {
    if !rooted(
        "tests::rotation::reliability::parking_a_replacement_then_the_original_secret_preserves_original_quarantine",
    ) {
        return;
    }
    runtime().block_on(async {
        let (native, sequence) = crate::tests::slot_sequence::harness(Arc::from(
            minicode_integrations::codex::harness(),
        ));
        let (f, ops, _, manager, _, usage) =
            services_with_codex(Arc::new(NoHttp), Clock::system(), native).await;
        let id = "77777777-7777-4777-8777-777777777777";
        let mut record = f.pool.record(Provider::Codex, id).await.unwrap();
        record.refresh_uncertain = true;
        record.refresh_retried = true;
        f.pool.store.save(&record).await.unwrap();
        let original = login("B");
        let Credential::CodexAuth { auth_json } = &original else {
            unreachable!()
        };
        let mut fresh: serde_json::Value = serde_json::from_str(auth_json).unwrap();
        fresh["tokens"]["refresh_token"] = "replacement-refresh".into();
        let replacement = Credential::CodexAuth {
            auth_json: fresh.to_string(),
        };
        sequence
            .lock()
            .unwrap()
            .extend([replacement, original.clone()]);
        ops.park(Provider::Codex, "default".into(), Running::Refuse)
            .await
            .unwrap();
        assert_eq!(
            f.pool
                .parked(Provider::Codex, id)
                .await
                .unwrap()
                .unwrap()
                .secrets()
                .unwrap(),
            original.secrets().unwrap()
        );
        let stored = f.pool.record(Provider::Codex, id).await.unwrap();
        assert!(stored.refresh_uncertain && stored.refresh_retried);
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn refusing_quarantined_activation_preserves_the_destination_hold() {
    if !rooted(
        "tests::rotation::reliability::refusing_quarantined_activation_preserves_the_destination_hold",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, mut held, usage) = services().await;
        let id = "77777777-7777-4777-8777-777777777777";
        let mut record = f.pool.record(Provider::Codex, id).await.unwrap();
        record.refresh_uncertain = true;
        record.refresh_retried = true;
        f.pool.store.save(&record).await.unwrap();
        held.retry_at = Some(f.pool.now() + 7_200_000);
        held.identity_key = Some("A".into());
        let expected = serde_json::to_string(&held).unwrap();
        let text = expected.clone();
        f.db.write(move |tx| {
            tx.execute("DELETE FROM account_usage", [])?;
            tx.execute("INSERT INTO account_usage(source,result,fetched_at) VALUES ('place:codex:default',?1,0)", [text])?;
            Ok(())
        }).await.unwrap();
        let failure = ops.activate(Provider::Codex, id.into(), "default".into(), Running::Refuse).await.err().unwrap();
        assert_eq!(minicode_kernel::error::BackendError::from(failure).reason.as_deref(), Some("reconnect_needed"));
        let actual: Option<String> = f.db.read(|conn| Ok(conn.query_row("SELECT result FROM account_usage WHERE source='place:codex:default'", [], |row| row.get(0)).optional()?)).await.unwrap();
        assert_eq!(actual.as_deref(), Some(expected.as_str()));
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn a_quarantined_chain_cannot_be_activated_or_cleared_by_parking_the_same_secret() {
    if !rooted(
        "tests::rotation::reliability::a_quarantined_chain_cannot_be_activated_or_cleared_by_parking_the_same_secret",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, _, usage) = services().await;
        let id = "77777777-7777-4777-8777-777777777777";
        let mut record = f.pool.record(Provider::Codex, id).await.unwrap();
        record.refresh_uncertain = true;
        record.refresh_retried = true;
        f.pool.store.save(&record).await.unwrap();
        f.folder(".pi/agent");
        let failure = ops
            .activate(Provider::Codex, id.into(), "@pi".into(), Running::Refuse)
            .await
            .err()
            .unwrap();
        assert_eq!(
            minicode_kernel::error::BackendError::from(failure)
                .reason
                .as_deref(),
            Some("reconnect_needed")
        );
        let slot = f.pool.slot(Provider::Codex, "@pi").await.unwrap();
        assert!(slot.read().await.unwrap().is_none());
        slot.write(&login("B"), None).await.unwrap();
        crate::sweep::Sweeper::default()
            .sweep(&f.pool, Provider::Codex)
            .await
            .unwrap();
        let swept = f.pool.record(Provider::Codex, id).await.unwrap();
        assert!(swept.refresh_uncertain && swept.refresh_retried);
        ops.park(Provider::Codex, "@pi".into(), Running::Refuse)
            .await
            .unwrap();
        let stored = f.pool.record(Provider::Codex, id).await.unwrap();
        assert!(stored.refresh_uncertain && stored.refresh_retried);
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn reliability_pi_custom_auth_refuses_guarded_activation() {
    if !rooted(
        "tests::rotation::reliability::reliability_pi_custom_auth_refuses_guarded_activation",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, settings, manager, report, usage) = services().await;
        let pi = f.home.join(".pi/agent");
        std::fs::create_dir_all(&pi).unwrap();
        let slot = f.pool.slot(Provider::Codex, "@pi").await.unwrap();
        slot.write(&login("A"), None).await.unwrap();
        std::fs::remove_file(f.native().join("auth.json")).unwrap();
        let mut expected = guard(&ops, settings, report).await;
        expected.request.place_id = "@pi".into();
        expected.current_source = UsageSource::Pool { provider: AccountProvider::Codex, account_id: expected.request.from_account_id.clone() };
        let key = crate::usage::pool_key(Provider::Codex, &expected.request.from_account_id);
        f.db.write(move |tx| { tx.execute("INSERT INTO account_usage SELECT ?1, result, fetched_at FROM account_usage WHERE source = 'place:codex:default'", [key])?; Ok(()) }).await.unwrap();
        let before = std::fs::read(pi.join("auth.json")).unwrap();
        for config in [
            r#"{"providers":{"openai-codex":{"baseUrl":"https://custom.invalid"}}}"#,
            r#"{"providers":{"openai-codex":{"apiKey":"fake-key"}}}"#,
            r#"{"providers":{"openai-codex":{"models":[{"id":"fake","headers":{}}]}}}"#,
            r#"{"providers":{"openai-codex":{"modelOverrides":{"fake":{"authHeader":true}}}}}"#,
            "invalid JSON",
        ] {
            std::fs::write(pi.join("models.json"), config).unwrap();
            assert!(ops.activate_rotation(Provider::Codex, expected.clone()).await.is_err(), "custom/unknown Pi authentication was rotated: {config}");
            assert_eq!(std::fs::read(pi.join("auth.json")).unwrap(), before);
        }
        std::fs::remove_file(pi.join("models.json")).unwrap();
        std::fs::create_dir(pi.join("models.json")).unwrap();
        assert!(ops.activate_rotation(Provider::Codex, expected.clone()).await.is_err());
        std::fs::remove_dir(pi.join("models.json")).unwrap();
        ops.activate_rotation(Provider::Codex, expected).await.unwrap();
        assert!(std::fs::read_to_string(pi.join("auth.json")).unwrap().contains("access-B"));
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn reliability_written_target_survives_ghost_recovery_before_sweep() {
    if !rooted(
        "tests::rotation::reliability::reliability_written_target_survives_ghost_recovery_before_sweep",
    ) {
        return;
    }
    runtime().block_on(async {
        use crate::{journal::JournalEntry, store::SecretSlot, records::CredentialExt};
        let (f, ops, settings, manager, report, usage) = services().await;
        let expected = guard(&ops, settings, report).await;
        let op = f.pool.journal.begin(OperationKind::Activate, Provider::Codex, &[JournalPlace { place_id: "default".into(), path: f.native().to_string_lossy().into() }]).await.unwrap();
        let mut old = f.pool.record(Provider::Codex, &expected.request.from_account_id).await.unwrap();
        old.op_id = Some(op.0.clone());
        f.pool.save_parked(&old, Some(&login("A"))).await.unwrap();
        f.pool.journal.note(&op, JournalEntry::Cleared { place_id: "default".into(), account_id: Some(old.id), fingerprint: login("A").fingerprint().unwrap() }).await.unwrap();
        let id = expected.request.to_account_id;
        let mut target = f.pool.record(Provider::Codex, &id).await.unwrap();
        target.op_id = Some(op.0.clone());
        f.pool.store.save(&target).await.unwrap();
        f.pool.store.write_secret(Provider::Codex, &id, SecretSlot::Tracked, &login("B")).await.unwrap();
        f.pool.store.clear_secret(Provider::Codex, &id, SecretSlot::Credential).await.unwrap();
        f.pool.journal.note(&op, JournalEntry::Written { place_id: "default".into(), account_id: id.clone(), fingerprint: login("B").fingerprint().unwrap(), replaces: None }).await.unwrap();
        let newer = crate::records::Credential::CodexAuth { auth_json: r#"{"tokens":{"account_id":"A","access_token":"new-A","refresh_token":"new-refresh-A"}}"#.into() };
        f.pool.slot(Provider::Codex, "default").await.unwrap().write(&newer, None).await.unwrap();
        { let held = ops.lock().lock().await; Reconciler::new(f.pool.clone()).reconcile(&held).await.unwrap(); }
        manager.stop().await;
        let reconciler = Reconciler::new(f.pool.clone());
        let (restarted, _, _) = f.manager(&reconciler).await;
        assert!(f.pool.parked(Provider::Codex, &id).await.unwrap().is_some(), "target existed only as a tracked copy discarded on restart");
        let old = f.pool.records(Provider::Codex).await.unwrap().into_iter().find(|r| r.identity_key == "A").unwrap();
        assert_eq!(f.pool.parked(Provider::Codex, &old.id).await.unwrap().unwrap().secrets().unwrap(), newer.secrets().unwrap());
        assert!(f.pool.slot(Provider::Codex, "default").await.unwrap().read().await.unwrap().is_none());
        usage.stop().await;
        restarted.stop().await;
    });
}

async fn live_ghost_activation(automatic: bool) {
    let (f, ops, settings, manager, report, usage) = services().await;
    let expected = guard(&ops, settings, report).await;
    let target = expected.request.to_account_id.clone();
    let owned = ops.clone();
    let task = tokio::spawn(async move {
        if automatic {
            owned.activate_rotation(Provider::Codex, expected).await
        } else {
            owned
                .activate(Provider::Codex, target, "default".into(), Running::Refuse)
                .await
        }
    });
    let pause = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap()).join("pause");
    tokio::time::timeout(WAIT, async {
        while !pause.join("accounts.op.before_finish.reached").exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        std::fs::read_to_string(f.native().join("auth.json"))
            .unwrap()
            .contains("access-B")
    );
    assert!(
        !task.is_finished(),
        "activation answered before final ghost settlement"
    );
    let newer = crate::records::Credential::CodexAuth { auth_json: r#"{"tokens":{"account_id":"A","access_token":"new-A","refresh_token":"new-refresh-A"}}"#.into() };
    f.pool
        .slot(Provider::Codex, "default")
        .await
        .unwrap()
        .write(&newer, None)
        .await
        .unwrap();
    std::fs::write(pause.join("accounts.op.before_finish.release"), "").unwrap();
    let error = task.await.unwrap().unwrap_err();
    assert!(error.to_string().contains("requested login"), "{error}");
    assert_eq!(
        f.journal_rows().await,
        0,
        "conclusive custody recovery can finish the row"
    );
    assert!(
        f.pool
            .parked(Provider::Codex, "77777777-7777-4777-8777-777777777777")
            .await
            .unwrap()
            .is_some()
    );
    usage.stop().await;
    manager.stop().await;
    let (restarted, _, _) = f.manager(&Reconciler::new(f.pool.clone())).await;
    assert!(
        f.pool
            .parked(Provider::Codex, "77777777-7777-4777-8777-777777777777")
            .await
            .unwrap()
            .is_some()
    );
    let old = f
        .pool
        .records(Provider::Codex)
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.identity_key == "A")
        .unwrap();
    assert_eq!(
        f.pool
            .parked(Provider::Codex, &old.id)
            .await
            .unwrap()
            .unwrap()
            .secrets()
            .unwrap(),
        newer.secrets().unwrap()
    );
    restarted.stop().await;
}

#[test]
fn reliability_manual_activation_reports_displaced_target_after_ghost() {
    if !rooted_paused(
        "tests::rotation::reliability::reliability_manual_activation_reports_displaced_target_after_ghost",
        "accounts.op.before_finish",
    ) {
        return;
    }
    runtime().block_on(live_ghost_activation(false));
}

#[test]
fn reliability_automatic_activation_reports_displaced_target_after_ghost() {
    if !rooted_paused(
        "tests::rotation::reliability::reliability_automatic_activation_reports_displaced_target_after_ghost",
        "accounts.op.before_finish",
    ) {
        return;
    }
    runtime().block_on(live_ghost_activation(true));
}

#[derive(Default)]
struct DeclinedRefresh(std::sync::atomic::AtomicUsize);
#[async_trait::async_trait]
impl HttpClient for DeclinedRefresh {
    async fn send(&self, request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        assert_eq!(request.url, crate::oauth::CODEX_TOKEN_URL);
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(HttpOutcome::Response {
            status: 429,
            headers: vec![("Retry-After".into(), "3600".into())],
            body: bytes::Bytes::from_static(b"{}"),
        })
    }
}

#[test]
fn reliability_auto_id_token_refresh_honors_provider_hold_but_manual_force_remains() {
    if !rooted(
        "tests::rotation::reliability::reliability_auto_id_token_refresh_honors_provider_hold_but_manual_force_remains",
    ) {
        return;
    }
    runtime().block_on(async {
        let http = Arc::new(DeclinedRefresh::default());
        let (f, ops, settings, manager, report, usage) =
            services_on(http.clone(), Clock::system()).await;
        let mut credential = match login("B") {
            crate::records::Credential::CodexAuth { auth_json } => {
                serde_json::from_str::<serde_json::Value>(&auth_json).unwrap()
            }
            _ => unreachable!(),
        };
        credential["tokens"]
            .as_object_mut()
            .unwrap()
            .remove("id_token");
        let credential = crate::records::Credential::CodexAuth {
            auth_json: credential.to_string(),
        };
        let id = "77777777-7777-4777-8777-777777777777";
        f.pool
            .store
            .write_secret(
                Provider::Codex,
                id,
                crate::store::SecretSlot::Credential,
                &credential,
            )
            .await
            .unwrap();
        let expected = guard(&ops, settings.clone(), report.clone()).await;
        assert!(
            ops.activate_rotation(Provider::Codex, expected)
                .await
                .is_err()
        );
        assert_eq!(http.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(ops.rotation_refresh_retry_at(id).unwrap() > f.pool.now() + 15 * 60_000);
        settings
            .edit_rotation(AccountRotationSetParams::Provider {
                provider: AccountProvider::Codex,
                enabled: true,
            })
            .await
            .unwrap();
        let expected = guard(&ops, settings, report).await;
        let error = ops
            .activate_rotation(Provider::Codex, expected)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("provider refresh hold"),
            "{error}"
        );
        assert_eq!(http.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(
            ops.activate(
                Provider::Codex,
                id.into(),
                "default".into(),
                Running::Refuse
            )
            .await
            .is_err()
        );
        assert_eq!(
            http.0.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "explicit manual force-refresh semantics changed"
        );
        usage.stop().await;
        manager.stop().await;
    });
}

async fn interrupted_written_target(f: &Fixture) -> (crate::journal::OpId, String) {
    use crate::{journal::JournalEntry, records::CredentialExt, store::SecretSlot};
    let id = "77777777-7777-4777-8777-777777777777".to_owned();
    let op = f
        .pool
        .journal
        .begin(
            OperationKind::Activate,
            Provider::Codex,
            &[JournalPlace {
                place_id: "default".into(),
                path: f.native().to_string_lossy().into(),
            }],
        )
        .await
        .unwrap();
    let mut target = f.pool.record(Provider::Codex, &id).await.unwrap();
    target.op_id = Some(op.0.clone());
    f.pool.store.save(&target).await.unwrap();
    f.pool
        .store
        .write_secret(Provider::Codex, &id, SecretSlot::Tracked, &login("B"))
        .await
        .unwrap();
    f.pool
        .store
        .clear_secret(Provider::Codex, &id, SecretSlot::Credential)
        .await
        .unwrap();
    f.pool
        .journal
        .note(
            &op,
            JournalEntry::Written {
                place_id: "default".into(),
                account_id: id.clone(),
                fingerprint: login("B").fingerprint().unwrap(),
                replaces: None,
            },
        )
        .await
        .unwrap();
    (op, id)
}

#[test]
fn reliability_inconclusive_written_recovery_keeps_target_and_journal_until_repaired() {
    if !rooted(
        "tests::rotation::reliability::reliability_inconclusive_written_recovery_keeps_target_and_journal_until_repaired",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, _ops, _, manager, _, usage) = services().await;
        let (_, id) = interrupted_written_target(&f).await;
        std::fs::write(f.native().join("auth.json"), "invalid JSON").unwrap();
        manager.stop().await;
        let (restarted, _, allowed) = f.manager(&Reconciler::new(f.pool.clone())).await;
        assert_eq!(restarted.status(), ManagerStatus::Initializing);
        assert_eq!(f.journal_rows().await, 1);
        assert!(
            f.pool.parked(Provider::Codex, &id).await.unwrap().is_none(),
            "unknown holder is not conclusive absence"
        );
        assert!(
            f.pool
                .store
                .read_secret(Provider::Codex, &id, crate::store::SecretSlot::Tracked)
                .await
                .unwrap()
                .is_some(),
            "initialization discarded recoverable target"
        );
        let crate::records::Credential::CodexAuth { auth_json } = login("A") else {
            unreachable!()
        };
        std::fs::write(f.native().join("auth.json"), auth_json).unwrap();
        retried_until(&restarted, &allowed, ManagerStatus::Managing).await;
        assert_eq!(f.journal_rows().await, 0);
        assert!(f.pool.parked(Provider::Codex, &id).await.unwrap().is_some());
        usage.stop().await;
        restarted.stop().await;
    });
}

#[test]
fn reliability_written_recovery_preserves_newer_active_and_other_operation_ownership() {
    if !rooted(
        "tests::rotation::reliability::reliability_written_recovery_preserves_newer_active_and_other_operation_ownership",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _, manager, _, usage) = services().await;
        for another_operation in [false, true] {
            let (_, id) = interrupted_written_target(&f).await;
            let mut native = login("B");
            if another_operation {
                let mut target = f.pool.record(Provider::Codex, &id).await.unwrap();
                target.op_id = Some("another-operation".into());
                f.pool.store.save(&target).await.unwrap();
                native = login("A");
            } else if let crate::records::Credential::CodexAuth { auth_json } = &mut native {
                let mut json: serde_json::Value = serde_json::from_str(auth_json).unwrap();
                json["tokens"]["access_token"] = "new-B".into();
                json["tokens"]["refresh_token"] = "new-refresh-B".into();
                *auth_json = json.to_string();
            }
            f.pool
                .slot(Provider::Codex, "default")
                .await
                .unwrap()
                .write(&native, None)
                .await
                .unwrap();
            {
                let held = ops.lock().lock().await;
                Reconciler::new(f.pool.clone())
                    .reconcile(&held)
                    .await
                    .unwrap();
            }
            assert!(
                f.pool.parked(Provider::Codex, &id).await.unwrap().is_none(),
                "replayed tracked material owned by another holder/operation"
            );
            assert_eq!(
                f.pool
                    .slot(Provider::Codex, "default")
                    .await
                    .unwrap()
                    .read()
                    .await
                    .unwrap()
                    .unwrap()
                    .secrets()
                    .unwrap(),
                native.secrets().unwrap()
            );
            assert_eq!(f.journal_rows().await, 0);
        }
        usage.stop().await;
        manager.stop().await;
    });
}
