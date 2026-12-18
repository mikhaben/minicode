use super::super::tests::{Scratch, service_with};
use super::tests::{TestPayload, mismatch};
use super::*;

fn identity_refusal(reason: &'static str, current: Option<Value>) -> BackendError {
    let mut error = BackendError::new(ErrorCode::Conflict, "unstructured text names no identity")
        .with_reason(reason);
    error.current = current.map(Box::new);
    error.retryable = true;
    error
}

#[test]
fn remote_identity_refusals_are_terminal_even_if_marked_retryable() {
    for reason in ["environment_mismatch", "environment_unknown"] {
        let error = identity_refusal(reason, None);
        let stderr = serde_json::to_string(&error).unwrap();
        let (parsed, disposition) = install_refusal(&stderr).unwrap();
        assert_eq!(parsed, error);
        assert_eq!(disposition, Refusal::FailedRemembered, "{reason}");
    }
}

#[tokio::test]
async fn remote_same_identity_proceeds_with_guarded_install() {
    admission(None, None).await;
}

#[tokio::test]
async fn remote_different_identity_parks_without_backoff_or_reupload() {
    admission(
        Some(identity_refusal(
            "environment_mismatch",
            Some(serde_json::json!({"environmentId": "other"})),
        )),
        Some(MachineProblemKind::Unknown),
    )
    .await;
}

#[tokio::test]
async fn remote_unknown_identity_parks_as_update_required_without_reupload() {
    admission(
        Some(identity_refusal("environment_unknown", None)),
        Some(MachineProblemKind::ProtocolMismatch),
    )
    .await;
}

#[tokio::test]
async fn remote_malformed_identity_refusal_parks_as_update_required() {
    for current in [
        None,
        Some(Value::Null),
        Some(serde_json::json!({"environmentId": 42})),
        Some(serde_json::json!({"environmentId": ""})),
    ] {
        admission(
            Some(identity_refusal("environment_mismatch", current)),
            Some(MachineProblemKind::ProtocolMismatch),
        )
        .await;
    }
}

async fn admission(refusal: Option<BackendError>, problem: Option<MachineProblemKind>) {
    let root = Scratch::new();
    let (mut service, store) = service_with(&root, false).await;
    Arc::get_mut(&mut service.inner).unwrap().payload = Arc::new(TestPayload);
    service
        .inner
        .settings
        .set(SettingChange::MachinesUpdateMode(MachineUpdateMode::Auto))
        .await
        .unwrap();
    let stored = service.inner.machines.stored("m1").await.unwrap();
    service.state().seam = Some(AttemptSeam {
        bridges: [Err(mismatch()), Err(mismatch())].into(),
        installs: [refusal.map_or(Ok(None), Err)].into(),
        ..Default::default()
    });
    let cancel = CancellationToken::new();
    let error = service
        .attempt("m1", &SshConnection::default(), &cancel)
        .await
        .unwrap_err();
    let expected_reason = match problem {
        None => "daemon_starting",
        Some(MachineProblemKind::Unknown) => "environment_mismatch",
        _ => "protocol_mismatch",
    };
    assert_eq!(error.reason.as_deref(), Some(expected_reason), "{error:?}");
    let retry = service.record_attempt_failure("m1", &error).await;
    assert_eq!(retry, problem.is_none());
    if let Some(kind) = problem {
        let parked = service.state().parked["m1"].clone();
        assert_eq!(parked.kind, kind);
        if kind == MachineProblemKind::Unknown {
            assert_eq!(
                parked.message,
                format!(
                    "{} answered as environment other where {} was saved; set it up again",
                    stored.name, stored.environment_id
                )
            );
        } else {
            assert_eq!(parked.message, "Update required");
        }
        assert!(matches!(service.turn("m1", &cancel), Turn::Wait));
    }
    assert!(
        service
            .state()
            .updates_tried
            .contains_key(&("m1".into(), "build".into()))
    );
    assert_eq!(
        service.state().seam.as_ref().unwrap().environments,
        [Some(stored.environment_id)]
    );
    service.unpark(None).await;
    let next = service
        .attempt("m1", &SshConnection::default(), &cancel)
        .await
        .unwrap_err();
    let next_reason = if problem == Some(MachineProblemKind::Unknown) {
        "environment_mismatch"
    } else {
        "protocol_mismatch"
    };
    assert_eq!(next.reason.as_deref(), Some(next_reason));
    if problem == Some(MachineProblemKind::Unknown) {
        assert!(!service.record_attempt_failure("m1", &next).await);
        assert_eq!(service.state().parked["m1"].message, error.message);
        assert_eq!(
            service.state().parked["m1"].kind,
            MachineProblemKind::Unknown
        );
        assert!(matches!(service.turn("m1", &cancel), Turn::Wait));
    }
    assert_eq!(service.state().seam.as_ref().unwrap().uploads, 1);
    service.stop().await;
    store.close().await.unwrap();
}

#[tokio::test]
async fn remote_linked_automatic_update_does_not_request_identity_admission() {
    let root = Scratch::new();
    let (mut service, store) = service_with(&root, false).await;
    Arc::get_mut(&mut service.inner).unwrap().payload = Arc::new(TestPayload);
    service
        .inner
        .settings
        .set(SettingChange::MachinesUpdateMode(MachineUpdateMode::Auto))
        .await
        .unwrap();
    service.state().seam = Some(AttemptSeam {
        installs: [Ok(None)].into(),
        ..Default::default()
    });
    let stored = service.inner.machines.stored("m1").await.unwrap();
    let remote = BuildOrder {
        version: Some("0.0.1".into()),
        committed_at: Some(1),
    };
    assert!(
        service
            .auto_update(
                "m1",
                &stored.ssh,
                &SshConnection::default(),
                None,
                Some(&remote),
                &CancellationToken::new()
            )
            .await
            .unwrap()
    );
    assert_eq!(service.state().seam.as_ref().unwrap().environments, [None]);
    service.stop().await;
    store.close().await.unwrap();
}
