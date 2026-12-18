use super::*;

#[tokio::test]
async fn in_process_updates_take_the_automation() {
    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let id = SessionId(engine.create("create").await);
    let patch = SessionPatch {
        automation_id: Some("nightly".to_owned()),
        ..SessionPatch::default()
    };
    let summary = engine
        .core()
        .update_session(AppId::MINICODE, &id, patch)
        .await
        .unwrap();
    assert_eq!(summary.revision, 2);
    let value = read_session(&engine.fixture.store, AppId::MINICODE, &id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(value.session.automation_id.as_deref(), Some("nightly"));
    let blank = SessionPatch {
        title: Some(String::new()),
        ..SessionPatch::default()
    };
    let error = engine
        .core()
        .update_session(AppId::MINICODE, &id, blank)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);
    engine.stop().await;
}
