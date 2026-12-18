use super::*;

async fn turned_off_after(
    consumers: Arc<Scripted>,
    change: impl AsyncFnOnce(&AccountOperations),
    until: usize,
) -> Vec<RotationOutcome> {
    let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
        consumers.clone(),
        minicode_kernel::Clock::system(),
    )
    .await;
    let settings = service.settings.clone();
    let usage = service.usage.clone();
    let stop = CancellationToken::new();
    let job = tokio::spawn(service.run(stop.clone()));
    job_until(&consumers, "prepare ran", || consumers.prepared() >= 1).await;
    change(&ops).await;
    settings
        .edit_rotation(AccountRotationSetParams::Provider {
            provider: minicode_protocol::accounts::AccountProvider::Codex,
            enabled: false,
        })
        .await
        .unwrap();
    job_until(&consumers, "the wait ended", || {
        consumers.outcomes().len() >= until
    })
    .await;
    stop.cancel();
    job.await.unwrap();
    usage.stop().await;
    manager.stop().await;
    consumers.outcomes()
}

#[test]
fn rotation_off_after_a_stop_with_the_old_account_bound_gives_the_turn_back() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_off_after_a_stop_with_the_old_account_bound_gives_the_turn_back",
    ) {
        return;
    }
    runtime().block_on(async {
        let outcomes = turned_off_after(Scripted::new(false), async |_| {}, 1).await;
        assert_eq!(outcomes, [RotationOutcome::NotSwitched]);
    });
}

#[test]
fn rotation_off_after_a_stop_with_a_third_account_bound_blocks() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_off_after_a_stop_with_a_third_account_bound_blocks",
    ) {
        return;
    }
    runtime().block_on(async {
        let third = async |ops: &AccountOperations| {
            set_login(ops, &crate::tests::rotation::login("C")).await;
        };
        let outcomes = turned_off_after(Scripted::new(false), third, 1).await;
        assert_eq!(outcomes, [RotationOutcome::Unknown]);
    });
}

#[test]
fn rotation_off_after_a_stop_with_the_target_bound_finishes_as_switched() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_off_after_a_stop_with_the_target_bound_finishes_as_switched",
    ) {
        return;
    }
    runtime().block_on(async {
        let target = async |ops: &AccountOperations| {
            set_login(ops, &crate::tests::rotation::login("B")).await;
        };
        let outcomes = turned_off_after(Scripted::new(false), target, 1).await;
        assert_eq!(outcomes, [RotationOutcome::Switched]);
    });
}

#[test]
fn rotation_off_with_nothing_stopped_ends_as_superseded() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_off_with_nothing_stopped_ends_as_superseded",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(false);
        *consumers.prepare_blockers.lock().unwrap() = vec![RotationBlocker {
            session_id: "busy".into(),
            reason: "foreground_tool".into(),
        }];
        let outcomes = turned_off_after(consumers, async |_| {}, 1).await;
        assert_eq!(outcomes, [RotationOutcome::Superseded]);
    });
}

#[test]
fn rotation_off_at_boot_with_the_old_account_bound_gives_the_turn_back() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_off_at_boot_with_the_old_account_bound_gives_the_turn_back",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(true);
        let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let snapshot = ops.snapshot(Provider::Codex).await.unwrap();
        let from = snapshot.places[0]
            .login
            .as_ref()
            .unwrap()
            .account_id
            .clone();
        consumers.saved.lock().unwrap().push(RotationRequest {
            operation_id: "boot".into(),
            provider: minicode_protocol::accounts::AccountProvider::Codex,
            place_id: "default".into(),
            from_account_id: from,
            to_account_id: "77777777-7777-4777-8777-777777777777".into(),
            session_ids: Vec::new(),
        });
        service
            .settings
            .edit_rotation(AccountRotationSetParams::Provider {
                provider: minicode_protocol::accounts::AccountProvider::Codex,
                enabled: false,
            })
            .await
            .unwrap();
        let usage = service.usage.clone();
        let stop = CancellationToken::new();
        let job = tokio::spawn(service.run(stop.clone()));
        job_until(&consumers, "the boot wait ended", || {
            !consumers.outcomes().is_empty()
        })
        .await;
        stop.cancel();
        job.await.unwrap();
        assert_eq!(consumers.outcomes(), [RotationOutcome::NotSwitched]);
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_a_control_change_after_a_stop_gives_the_turn_back() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_a_control_change_after_a_stop_gives_the_turn_back",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(false);
        let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.prepared(), 1);
        *ops.rotation
            .lock()
            .unwrap()
            .policy_generations
            .entry(Provider::Codex)
            .or_default() += 1;
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.outcomes(), [RotationOutcome::NotSwitched]);
        assert!(state_.0.is_empty());
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_a_control_change_after_a_stop_with_a_third_account_bound_blocks() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_a_control_change_after_a_stop_with_a_third_account_bound_blocks",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(false);
        let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        pass(&service, &mut state_).await.unwrap();
        set_login(&ops, &crate::tests::rotation::login("C")).await;
        *ops.rotation
            .lock()
            .unwrap()
            .policy_generations
            .entry(Provider::Codex)
            .or_default() += 1;
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.outcomes(), [RotationOutcome::Unknown]);
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_persistent_stale_reads_stop_nothing_across_retries() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_persistent_stale_reads_stop_nothing_across_retries",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(true);
        let clock = minicode_kernel::ManualClock::new(1_800_000_000_000);
        let (service, ops, manager, store) =
            crate::tests::rotation::coordinator_services(consumers.clone(), clock.clock()).await;
        let start = ops.pool().now();
        fresh_readings(&store, start).await;
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(state_.0.len(), 1, "selected while the reading was fresh");
        for retry in 1..=3 {
            let now = start + retry * 5 * 60_000 + 1;
            clock.set_ms(now);
            stale_current_reading(&store, now).await;
            pass(&service, &mut state_).await.unwrap();
            pass(&service, &mut state_).await.unwrap();
            assert_eq!(consumers.prepared(), 0, "retry {retry} stopped turns");
            assert!(
                !consumers.outcomes().contains(&RotationOutcome::Switched),
                "retry {retry} switched"
            );
        }
        assert!(
            std::fs::read_to_string(auth_file(&ops))
                .unwrap()
                .contains("access-A")
        );
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_boot_with_the_old_account_bound_returns_until_finish_is_ready() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_boot_with_the_old_account_bound_returns_until_finish_is_ready",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(true);
        consumers
            .answers
            .lock()
            .unwrap()
            .extend([not_ready(), not_ready()]);
        let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let snapshot = ops.snapshot(Provider::Codex).await.unwrap();
        let from = snapshot.places[0]
            .login
            .as_ref()
            .unwrap()
            .account_id
            .clone();
        consumers.saved.lock().unwrap().push(RotationRequest {
            operation_id: "boot".into(),
            provider: minicode_protocol::accounts::AccountProvider::Codex,
            place_id: "default".into(),
            from_account_id: from,
            to_account_id: "77777777-7777-4777-8777-777777777777".into(),
            session_ids: Vec::new(),
        });
        let mut state_ = passes();
        pass_recovering(&service, &mut state_, true).await.unwrap();
        assert_ne!(state(&ops).0, AccountRotationState::Blocked);
        assert_eq!(state_.0.len(), 1, "the wait owns the next resume");
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(state_.0.len(), 1);
        pass(&service, &mut state_).await.unwrap();
        assert!(state_.0.is_empty());
        assert_eq!(
            consumers.outcomes(),
            [RotationOutcome::NotSwitched; 3],
            "a third of three finishes answered ready"
        );
        assert_eq!(state(&ops), (AccountRotationState::Observing, None));
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_boot_with_a_third_account_bound_stays_blocked() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::rotation_boot_with_a_third_account_bound_stays_blocked",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(false);
        let (service, _ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        consumers.saved.lock().unwrap().push(RotationRequest {
            operation_id: "boot".into(),
            provider: minicode_protocol::accounts::AccountProvider::Codex,
            place_id: "default".into(),
            from_account_id: "some-other-account".into(),
            to_account_id: "yet-another-account".into(),
            session_ids: Vec::new(),
        });
        let mut state_ = passes();
        pass_recovering(&service, &mut state_, true).await.unwrap();
        assert_eq!(consumers.outcomes(), [RotationOutcome::Unknown]);
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn unresolved_mutation_keeps_rotation_admission_until_the_fence_drains() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::unresolved_mutation_keeps_rotation_admission_until_the_fence_drains",
    ) {
        return;
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let consumers = Arc::new(Consumers::default());
            let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
                consumers.clone(),
                minicode_kernel::Clock::system(),
            )
            .await;
            let path =
                crate::places::place_path(&ops.pool().env, Provider::Codex, "default").unwrap();
            let fence = ops.pool().occupancy.leases().fence(&[path]).await.unwrap();
            let request = RotationRequest {
                operation_id: "pending-recovery".into(),
                provider: minicode_protocol::accounts::AccountProvider::Codex,
                place_id: "default".into(),
                from_account_id: "A".into(),
                to_account_id: "B".into(),
                session_ids: Vec::new(),
            };
            let refused = service
                .abandon(request.clone(), RotationOutcome::Unknown)
                .await
                .unwrap_err();
            assert_eq!(refused.reason.as_deref(), Some("account_mutation_pending"));
            assert_eq!(
                consumers
                    .abandoned
                    .load(std::sync::atomic::Ordering::SeqCst),
                0
            );
            drop(fence);
            service
                .abandon(request, RotationOutcome::Unknown)
                .await
                .unwrap();
            assert_eq!(
                consumers
                    .abandoned
                    .load(std::sync::atomic::Ordering::SeqCst),
                1
            );
            service.usage.stop().await;
            manager.stop().await;
        });
}

#[test]
fn reliability_empty_place_releases_pending_rotation() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::reliability_empty_place_releases_pending_rotation",
    ) {
        return;
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let consumers = Arc::new(Consumers::default());
            let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
                consumers.clone(),
                minicode_kernel::Clock::system(),
            )
            .await;
            let config = service.settings.snapshot().await.unwrap();
            let (mut pending, mut watched, mut wanted, mut next) =
                (HashMap::new(), HashMap::new(), Vec::new(), RECHECK);
            service
                .pass(
                    Provider::Codex,
                    &config,
                    &mut pending,
                    &mut watched,
                    &mut wanted,
                    &mut next,
                    false,
                )
                .await
                .unwrap();
            assert_eq!(pending.len(), 1, "positive selection before manual Park");
            service
                .pass(
                    Provider::Codex,
                    &config,
                    &mut pending,
                    &mut watched,
                    &mut wanted,
                    &mut next,
                    false,
                )
                .await
                .unwrap();
            ops.park(
                Provider::Codex,
                "default".into(),
                crate::operations::Running::Refuse,
            )
            .await
            .unwrap();
            service
                .pass(
                    Provider::Codex,
                    &config,
                    &mut pending,
                    &mut watched,
                    &mut wanted,
                    &mut next,
                    false,
                )
                .await
                .unwrap();
            assert!(
                pending.is_empty(),
                "empty-place skip retained pending ownership"
            );
            assert_eq!(
                consumers
                    .abandoned
                    .load(std::sync::atomic::Ordering::SeqCst),
                1
            );
            service.usage.stop().await;
            manager.stop().await;
        });
}

#[test]
fn reliability_unchanged_failure_does_not_retry_on_usage_or_own_events() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::reliability_unchanged_failure_does_not_retry_on_usage_or_own_events",
    ) {
        return;
    }
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(async {
        use base64::Engine;
        let consumers = Arc::new(Consumers { ready: true, ..Default::default() });
        let clock = minicode_kernel::ManualClock::new(1_800_000_000_000);
        let (service, ops, manager, store) = crate::tests::rotation::coordinator_services(consumers.clone(), clock.clock()).await;
        let now = ops.pool().now();
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::json!({"exp": now / 1000 - 60}).to_string());
        let credential = crate::records::Credential::CodexAuth { auth_json: serde_json::json!({"tokens":{"account_id":"A","access_token": format!("e30.{payload}.sig"),"refresh_token":"refresh-A","id_token":"synthetic-id-token"}}).to_string() };
        ops.pool().slot(Provider::Codex, "default").await.unwrap().write(&credential, None).await.unwrap();
        let config = service.settings.snapshot().await.unwrap();
        let (mut pending, mut watched, mut wanted, mut next) = (HashMap::new(), HashMap::new(), Vec::new(), RECHECK);
        for _ in 0..2 {
            service.pass(Provider::Codex, &config, &mut pending, &mut watched, &mut wanted, &mut next, false).await.unwrap();
        }
        assert!(pending.is_empty(), "first failure must be completed");
        let generation = ops.rotation.lock().unwrap().generation(Provider::Codex);
        assert_eq!(consumers.prepared.load(std::sync::atomic::Ordering::SeqCst), 0, "the expired login refuses before anything stops");
        let mut report = usage("A", 100.0, 10);
        report.fetched_at = Some(now);
        report.windows[0].resets_at = Some(now + 3_600_000);
        let json = serde_json::to_string(&report).unwrap();
        store.write(move |tx| { tx.execute("INSERT OR REPLACE INTO account_usage (source,result,fetched_at) VALUES ('place:codex:default',?1,?2)", rusqlite::params![json,now])?; Ok(()) }).await.unwrap();
        for _ in 0..2 {
            ops.changed(Provider::Codex);
            service.pass(Provider::Codex, &config, &mut pending, &mut watched, &mut wanted, &mut next, false).await.unwrap();
        }
        assert_eq!(ops.rotation.lock().unwrap().generation(Provider::Codex), generation, "unchanged failure retried without its 15-minute delay");
        assert_eq!(consumers.prepared.load(std::sync::atomic::Ordering::SeqCst), 0, "unchanged failure stopped turns without its delay");
        assert!(pending.is_empty());
        clock.set_ms(now + 15 * 60_000);
        let now = ops.pool().now();
        let mut target = usage("B", 20.0, 10);
        target.fetched_at = Some(now);
        target.windows[0].resets_at = Some(now + 3_600_000);
        let mut current = target.clone();
        current.identity_key = Some("A".into());
        current.windows[0].used_percent = 100.0;
        let (target, current) = (serde_json::to_string(&target).unwrap(), serde_json::to_string(&current).unwrap());
        store.write(move |tx| {
            tx.execute("INSERT OR REPLACE INTO account_usage (source,result,fetched_at) VALUES ('place:codex:default',?1,?2)", rusqlite::params![current,now])?;
            tx.execute("UPDATE account_usage SET result=?1,fetched_at=?2 WHERE source='pool:codex:77777777-7777-4777-8777-777777777777'", rusqlite::params![target,now])?;
            Ok(())
        }).await.unwrap();
        service.pass(Provider::Codex, &config, &mut pending, &mut watched, &mut wanted, &mut next, false).await.unwrap();
        assert_eq!(pending.len(), 1, "retry must become eligible at the approved delay with fresh usage");
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn reliability_pi_custom_auth_blocks_before_consumer_enrollment() {
    if !crate::tests::rooted(
        "rotation::tests::service::off::reliability_pi_custom_auth_blocks_before_consumer_enrollment",
    ) {
        return;
    }
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(async {
        let consumers = Arc::new(Consumers::default());
        let (service, ops, manager, store) = crate::tests::rotation::coordinator_services(consumers.clone(), minicode_kernel::Clock::system()).await;
        let pi = ops.pool().env.home.join(".pi/agent");
        std::fs::create_dir_all(&pi).unwrap();
        let current = ops.pool().slot(Provider::Codex, "default").await.unwrap();
        let credential = current.read().await.unwrap().unwrap();
        ops.pool().slot(Provider::Codex, "@pi").await.unwrap().write(&credential, None).await.unwrap();
        current.clear(None).await.unwrap();
        let snapshot = ops.snapshot(Provider::Codex).await.unwrap();
        let id = snapshot.places.iter().find(|p| p.id == "@pi").unwrap().login.as_ref().unwrap().account_id.clone();
        let key = crate::usage::pool_key(Provider::Codex, &id);
        store.write(move |tx| { tx.execute("INSERT INTO account_usage SELECT ?1,result,fetched_at FROM account_usage WHERE source='place:codex:default'", [key])?; Ok(()) }).await.unwrap();
        std::fs::write(pi.join("models.json"), r#"{"providers":{"openai-codex":{"apiKey":"fake-custom"}}}"#).unwrap();
        let config = service.settings.snapshot().await.unwrap();
        let (mut pending, mut watched, mut wanted, mut next) = (HashMap::new(), HashMap::new(), Vec::new(), RECHECK);
        service.pass(Provider::Codex, &config, &mut pending, &mut watched, &mut wanted, &mut next, false).await.unwrap();
        assert!(pending.is_empty());
        assert_eq!(consumers.prepared.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(ops.rotation.lock().unwrap().views[&Provider::Codex].state, AccountRotationState::Blocked);
        std::fs::remove_file(pi.join("models.json")).unwrap();
        service.pass(Provider::Codex, &config, &mut pending, &mut watched, &mut wanted, &mut next, false).await.unwrap();
        assert_eq!(pending.len(), 1, "normal Pi OAuth remains eligible");
        service.pass(Provider::Codex, &config, &mut pending, &mut watched, &mut wanted, &mut next, false).await.unwrap();
        assert_eq!(consumers.prepared.load(std::sync::atomic::Ordering::SeqCst), 1);
        service.usage.stop().await;
        manager.stop().await;
    });
}
