use minicode_kernel::SessionId;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::automations::{AUTOMATION_ATTRIBUTES, RUN_AUTOMATION_ID};
use minicode_sessions::store::SessionStore;
use minicode_testkit::ScriptedHarness;

use super::Engine;

async fn write(engine: &Engine, sql: &'static str, session: &str, automation: Option<&str>) {
    let (session, automation) = (session.to_owned(), automation.map(str::to_owned));
    SessionStore::write(&engine.fixture.store, move |tx| {
        match automation {
            Some(automation) => tx.execute(
                sql,
                rusqlite::params![
                    session,
                    AUTOMATION_ATTRIBUTES,
                    RUN_AUTOMATION_ID,
                    automation
                ],
            )?,
            None => tx.execute(sql, [session])?,
        };
        Ok(())
    })
    .await
    .unwrap();
}

async fn run_session_of(engine: &Engine, session: &str, automation: &str) {
    write(
        engine,
        "INSERT INTO session_attributes (session_id, namespace, key, kind, value) \
         VALUES (?1, ?2, ?3, 'string', ?4)",
        session,
        Some(automation),
    )
    .await;
}

async fn refused(engine: &Engine, session: &str) {
    let error = engine
        .core()
        .discard_unstarted_session(&SessionId(session.to_owned()), "nightly")
        .await
        .expect_err("the discard is refused");
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Conflict, Some("not_an_unstarted_run_session"))
    );
    assert!(
        engine.fixture.find(session).await.is_some(),
        "{session} stays"
    );
}

#[tokio::test]
async fn a_discard_takes_only_an_unstarted_run_session_of_its_own_automation() {
    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let ordinary = engine.create("create-ordinary").await;
    refused(&engine, &ordinary).await;

    let other = engine.create("create-other").await;
    run_session_of(&engine, &other, "weekly").await;
    refused(&engine, &other).await;

    let started = engine.create("create-started").await;
    run_session_of(&engine, &started, "nightly").await;
    write(
        &engine,
        "UPDATE sessions SET has_user_message = 1 WHERE id = ?1",
        &started,
        None,
    )
    .await;
    refused(&engine, &started).await;

    let unstarted = engine.create("create-unstarted").await;
    run_session_of(&engine, &unstarted, "nightly").await;
    engine
        .core()
        .discard_unstarted_session(&SessionId(unstarted.clone()), "nightly")
        .await
        .unwrap();
    assert!(engine.fixture.find(&unstarted).await.is_none());
}
