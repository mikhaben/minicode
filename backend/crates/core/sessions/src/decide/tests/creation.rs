use super::*;

fn creation(depth: u32, may_orchestrate: bool) -> NewCreation {
    NewCreation {
        creator_id: "parent".into(),
        creator_harness: HarnessId::new("claude"),
        kind: CreationKind::Attached,
        depth,
        may_orchestrate,
        reports_at_creation: true,
    }
}

#[test]
fn an_attached_child_names_its_parent_and_nests_three_deep() {
    let mut child = value("child", Vec::new());
    admit_creation(&state(Vec::new()), &mut child, &creation(3, false)).unwrap();
    assert_eq!(child.session.parent_session_id.as_deref(), Some("parent"));
    assert_eq!(child.agent_mode, Some(AgentModeSetting::Off));
    let mut lead = value("lead", Vec::new());
    admit_creation(&state(Vec::new()), &mut lead, &creation(1, true)).unwrap();
    assert_eq!(lead.agent_mode, Some(AgentModeSetting::Orchestrate));
    let mut deep = value("deep", Vec::new());
    let Err(SessionError::Wire(error)) =
        admit_creation(&state(Vec::new()), &mut deep, &creation(4, true))
    else {
        panic!("a fourth level must be refused");
    };
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(error.reason.as_deref(), Some("agent_depth"));
    assert!(
        error.message.ends_with("max_agent_depth=3, asked for 4"),
        "{}",
        error.message
    );
}

#[test]
fn a_parent_runs_at_most_twenty_attached_children() {
    let mut children: Vec<SessionState> = (0..19)
        .map(|n| {
            let (mut child, _) = running(&format!("child-{n}"));
            child.value.session.parent_session_id = Some("parent".into());
            child
        })
        .collect();
    let mut fresh = value("fresh", Vec::new());
    fresh.session.parent_session_id = Some("parent".into());
    children.push(SessionState::saved(fresh));
    let (mut other, _) = running("other");
    other.value.session.parent_session_id = Some("elsewhere".into());
    children.push(other);
    let mut next = value("next", Vec::new());
    let full = state(children.clone());
    let Err(SessionError::Wire(error)) = admit_creation(&full, &mut next, &creation(1, false))
    else {
        panic!("a 21st running child must be refused");
    };
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(error.reason.as_deref(), Some("live_children"));
    assert!(
        error
            .message
            .ends_with("max_live_children=20, asked for 21"),
        "{}",
        error.message
    );
    children[0].value.status = SessionStatus::Idle;
    children[0].run = None;
    admit_creation(&state(children), &mut next, &creation(1, false)).unwrap();
    assert_eq!(next.session.parent_session_id.as_deref(), Some("parent"));
}

#[test]
fn idle_children_whose_history_is_dropped_leave_room_for_another() {
    let children = (0..20)
        .map(|n| {
            let mut child = value(&format!("child-{n}"), Vec::new());
            child.session.parent_session_id = Some("parent".into());
            SessionState {
                history_shed: true,
                ..SessionState::saved(child)
            }
        })
        .collect();
    let mut next = value("next", Vec::new());
    admit_creation(&state(children), &mut next, &creation(1, false)).unwrap();
}

#[test]
fn only_a_session_nobody_started_takes_agent_access() {
    let (owned, _) = running("s1");
    let mut next = owned.value.clone();
    apply_agent_mode(&owned, &mut next, AgentModeSetting::Operator).unwrap();
    assert_eq!(next.agent_mode, Some(AgentModeSetting::Operator));
    apply_agent_mode(&owned, &mut next, AgentModeSetting::Off).unwrap();
    assert_eq!(next.agent_mode, Some(AgentModeSetting::Off));
    let (mut child, _) = running("s2");
    child.value.session.parent_session_id = Some("s1".into());
    let mut next = child.value.clone();
    for mode in [AgentModeSetting::Operator, AgentModeSetting::Orchestrate] {
        let Err(SessionError::Wire(error)) = apply_agent_mode(&child, &mut next, mode) else {
            panic!("a child takes no {mode:?}");
        };
        assert_eq!(error.reason.as_deref(), Some("attached_session"));
    }
    apply_agent_mode(&child, &mut next, AgentModeSetting::Off).unwrap();
}

#[test]
fn a_configure_changes_each_setting_it_moved() {
    let before: Session = serde_json::from_value(serde_json::json!({
        "id": "s", "harness": "claude", "model": "claude:sonnet-5",
        "modelSettings": {"effort": "low", "thinking": "on"}, "runtimeMode": "supervised",
        "title": "", "cwd": "/repo",
    }))
    .unwrap();
    assert!(setting_changes(&before, &before).is_empty());
    let mut after = before.clone();
    after.model = "claude:opus-5".into();
    after.model_settings.insert("effort".into(), "high".into());
    after.model_settings.remove("thinking");
    after.runtime_mode = RuntimeMode::FullAccess;
    let change = |kind, key: Option<&str>, from: Option<&str>, to: Option<&str>| SettingChange {
        kind,
        key: key.map(str::to_owned),
        from: from.map(str::to_owned),
        to: to.map(str::to_owned),
    };
    assert_eq!(
        setting_changes(&before, &after),
        [
            change(
                SettingKind::Model,
                None,
                Some("claude:sonnet-5"),
                Some("claude:opus-5")
            ),
            change(
                SettingKind::RuntimeMode,
                None,
                Some("supervised"),
                Some("full-access")
            ),
            change(
                SettingKind::ModelSetting,
                Some("effort"),
                Some("low"),
                Some("high")
            ),
            change(
                SettingKind::ModelSetting,
                Some("thinking"),
                Some("on"),
                None
            ),
        ]
    );
}
