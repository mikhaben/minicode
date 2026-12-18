use std::ffi::OsString;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use minicode_agents::ledger::Ledger;
use minicode_harness::api::{Admission, HarnessSignal};
use minicode_kernel::{ManualClock, SessionId};
use minicode_protocol::minibot::MINIBOT_APP;
use minicode_protocol::organization::{PinsSet, PinsSetParams};
use minicode_protocol::sessions::{
    Actor, ActorKind, Block, HostProject, HostSession, ProjectsOpen, ProjectsOpenParams,
    QueuedMessage, SendingMessage, SendingMethod, SessionStatus, SessionsUpdate,
    SessionsUsageLimitUpdate, UserBlock,
};
use minicode_protocol::settings::{
    SettingChange, SettingKey, Settings, SettingsSet, SettingsSetParams,
};
use minicode_protocol::{AppId, Method};
use minicode_sessions::agents::{AgentCreation, CreationKind};
use minicode_sessions::errors::SessionError;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::ports::{AgentLedger, AutoArchiveKeep, AutoArchivePolicy, AutoArchiveScope};
use minicode_sessions::store::{SaveEvent, SessionStore};
use minicode_testkit::{ScriptStep, ScriptedHarness};
use rusqlite::Connection;
use serde_json::json;

use super::{Engine, Fixture, Wiring, changed, completed, user};
use crate::flow;
use crate::support::daemon::{Daemon, DaemonOptions, wait_for_file};
use crate::support::logs::{read_folder, wait_in_folder};

mod requests;
mod warm;

const START: i64 = 1_800_000_000_000;
const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;
const RECHECK: Duration = minicode_sessions::core::usage_resume::RECHECK;
const WAIT: Duration = Duration::from_secs(60);

const MINICODE: AutoArchivePolicy = AutoArchivePolicy {
    app: AppId::MINICODE,
    days: SettingKey::SessionsAutoArchiveDaysMinicode,
    scope: AutoArchiveScope::Every,
};

const SWEEP: i64 = START + HOUR;

struct Job {
    engine: Engine,
    clock: ManualClock,
    ledger: Arc<Ledger>,
}

impl Job {
    async fn boot() -> Job {
        tokio::time::pause();
        let fixture = Fixture::with_agents().await;
        fixture
            .settings()
            .set(SettingChange::SessionsAutoArchiveDaysMinibot(None))
            .await
            .unwrap();
        let job = Job::on(fixture, START, None).await;
        barrier(&job.engine).await;
        job.set_days(Settings::default().get(SettingKey::SessionsAutoArchiveDaysMinibot))
            .await;
        job.seed("anchor", MINIBOT_APP, None, START, |_| {}).await;
        job
    }

    async fn on(fixture: Fixture, at: i64, keep: Option<Arc<dyn AutoArchiveKeep>>) -> Job {
        Self::on_harness(
            fixture,
            at,
            keep,
            ScriptedHarness::new(vec![
                ScriptStep::Submit(Admission::Accepted),
                completed(),
                quiescent(),
            ]),
        )
        .await
    }

    async fn on_harness(
        fixture: Fixture,
        at: i64,
        keep: Option<Arc<dyn AutoArchiveKeep>>,
        harness: ScriptedHarness,
    ) -> Job {
        let clock = ManualClock::new(at);
        let ledger = Arc::new(Ledger::new());
        let engine = Engine::wired(
            fixture,
            harness,
            clock.clock(),
            Wiring {
                agents: Some(Arc::clone(&ledger) as Arc<dyn AgentLedger>),
                auto_archive: vec![MINICODE, minicode_minibot::AUTO_ARCHIVE],
                auto_archive_keep: keep,
                ..Wiring::default()
            },
        )
        .await;
        Job {
            engine,
            clock,
            ledger,
        }
    }

    async fn seed(
        &self,
        id: &str,
        app: AppId,
        parent: Option<&str>,
        at: i64,
        edit: impl FnOnce(&mut HostSession),
    ) {
        let fixture = &self.engine.fixture;
        let mut value = fixture.session(id, vec![user("u1", "Hello")]);
        value.app = app;
        value.created_at = at;
        value.updated_at = at;
        value.session.parent_session_id = parent.map(str::to_owned);
        edit(&mut value);
        let ids: Vec<String> = value
            .session
            .blocks
            .iter()
            .map(|block| block.id().to_owned())
            .collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let blocks = changed(&ids);
        let ledger = Arc::clone(&self.ledger);
        let creation = parent.map(|parent| AgentCreation {
            session_id: id.to_owned(),
            creator_id: parent.to_owned(),
            creator_harness: minicode_integrations::claude::ID,
            parent_id: Some(parent.to_owned()),
            kind: CreationKind::Attached,
            depth: 1,
            may_orchestrate: true,
            reports_at_creation: true,
        });
        SessionStore::write(&fixture.store, move |tx| {
            SessionStore::save(tx, &value, None, &blocks, &SaveEvent::Changed, None)?;
            if let Some(creation) = &creation {
                ledger.created(tx, creation)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    }

    async fn find(&self, id: &str) -> HostSession {
        self.engine.fixture.find(id).await.unwrap()
    }

    async fn archived(&self, id: &str) -> bool {
        self.find(id).await.archived
    }

    async fn set_days(&self, change: SettingChange) {
        self.engine.fixture.settings().set(change).await.unwrap();
    }

    async fn minicode_days(&self, days: u32) {
        self.set_days(SettingChange::SessionsAutoArchiveDaysMinicode(Some(days)))
            .await;
    }

    async fn update(&self, app: AppId, id: &str, archived: bool) {
        requests::update(self, app, id, archived).await;
    }

    async fn pin(&self, id: &str, app: AppId) {
        let sql =
            format!("INSERT INTO organization_pins (app, session_id) VALUES ('{app}', '{id}')");
        self.engine.fixture.sql(&sql).await;
    }

    async fn unpin(&self, id: &str) {
        let sql = format!("DELETE FROM organization_pins WHERE session_id = '{id}'");
        self.engine.fixture.sql(&sql).await;
    }

    async fn sweep(&self, at: i64) {
        let sentinel = format!("sentinel-{at}");
        self.seed(
            &sentinel,
            MINIBOT_APP,
            Some("anchor"),
            at - 7 * DAY - 1,
            |_| {},
        )
        .await;
        self.clock.set_ms(at);
        self.until(&sentinel).await;
    }

    async fn until(&self, id: &str) {
        let deadline = Instant::now() + WAIT;
        loop {
            tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
            barrier(&self.engine).await;
            if self.archived(id).await {
                return;
            }
            assert!(Instant::now() < deadline, "{id} never archived");
        }
    }

    async fn notices(&self) -> Vec<Vec<Option<String>>> {
        self.engine
            .fixture
            .rows("SELECT watcher_id FROM agent_batches WHERE kind = 'notice'")
            .await
    }
}

fn quiescent() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::ExecutionState {
        running: Vec::new(),
        agents: Vec::new(),
        known: true,
    })
}

async fn barrier(engine: &Engine) {
    assert!(
        engine
            .command(
                SessionsUsageLimitUpdate::NAME,
                "barrier",
                json!({"sessionId": "absent", "resumeAtReset": true}),
            )
            .await
            .is_err()
    );
}

type Edit = fn(&mut HostSession);

fn with_user(value: &mut HostSession, block: UserBlock) {
    value.session.blocks.push(Arc::new(Block::User(block)));
}

fn queued(value: &mut HostSession) {
    value.session.queued_messages.push(QueuedMessage {
        id: "q1".to_owned(),
        text: "Next".to_owned(),
        ..QueuedMessage::default()
    });
}

fn holding(value: &mut HostSession) {
    value.session.sending.push(SendingMessage {
        id: "held".to_owned(),
        method: SendingMethod::Send,
        text: "Wait".to_owned(),
        attachments: Vec::new(),
        presentation: None,
        follow_up: None,
        created: false,
        draft_block_id: None,
        refresh_title: false,
        until: i64::MAX,
        refused: None,
    });
}

fn drafting(value: &mut HostSession) {
    with_user(
        value,
        UserBlock {
            id: "draft".to_owned(),
            text: "Half a thought".to_owned(),
            draft: true,
            ..UserBlock::default()
        },
    );
}

fn running(value: &mut HostSession) {
    value.status = SessionStatus::Running;
    value.run_id = Some("r1".to_owned());
    value.session.busy = true;
}

fn asking(value: &mut HostSession) {
    value.session.pending_question =
        Some(serde_json::from_value(json!({ "requestId": "q1", "questions": [] })).unwrap());
}

fn inbox_asking(value: &mut HostSession) {
    value.session.inbox_ask = Some(
        serde_json::from_value(json!({
            "key": "k", "title": "t", "url": "https://github.com/fixture/repo/issues/1",
            "provider": "github",
        }))
        .unwrap(),
    );
}

#[tokio::test]
async fn a_minibot_sub_agent_past_its_age_archives_alone() {
    let job = Job::boot().await;
    let old = SWEEP - 7 * DAY - 1;
    job.seed("home", MINIBOT_APP, None, old, |_| {}).await;
    job.seed("helper", MINIBOT_APP, Some("home"), old, |_| {})
        .await;
    job.seed(
        "fresh",
        MINIBOT_APP,
        Some("home"),
        SWEEP - 7 * DAY + 60_000,
        |_| {},
    )
    .await;
    job.sweep(SWEEP).await;
    let helper = job.find("helper").await;
    assert!(helper.archived);
    assert_eq!(helper.archived_at, Some(SWEEP));
    assert_eq!(helper.archived_by.unwrap().kind, ActorKind::Daemon);
    assert_eq!(helper.updated_at, old);
    assert_eq!(job.notices().await, Vec::<Vec<Option<String>>>::new());
    let home = job.find("home").await;
    assert!(!home.archived);
    assert_eq!(home.revision, 1);
    assert!(!job.archived("fresh").await);
}

#[tokio::test]
async fn minibots_home_and_side_chats_never_archive() {
    let job = Job::boot().await;
    let ancient = SWEEP - 3000 * DAY;
    job.seed("home", MINIBOT_APP, None, ancient, |_| {}).await;
    job.seed("side", MINIBOT_APP, None, ancient, |_| {}).await;
    job.seed("helper", MINIBOT_APP, Some("side"), ancient, |_| {})
        .await;
    job.sweep(SWEEP).await;
    assert!(!job.archived("home").await);
    assert!(!job.archived("side").await);
    assert!(job.archived("helper").await);
}

#[tokio::test]
async fn minicode_archives_every_session_once_its_setting_is_on() {
    let job = Job::boot().await;
    let ancient = SWEEP - 3000 * DAY;
    job.seed("unread", AppId::MINICODE, None, ancient, |value| {
        value.seen_at = None;
    })
    .await;
    job.seed("linked", AppId::MINICODE, None, ancient, |value| {
        value.session.linked_work_item = serde_json::from_value(json!({
            "kind": "issue", "repo": "fixture/repo", "number": 1,
            "url": "https://github.com/fixture/repo/issues/1",
        }))
        .unwrap();
    })
    .await;
    job.sweep(SWEEP).await;
    assert!(!job.archived("unread").await, "the default is off");
    assert!(!job.archived("linked").await, "the default is off");

    job.minicode_days(1).await;
    job.sweep(SWEEP + HOUR).await;
    assert!(job.archived("unread").await);
    assert!(job.archived("linked").await);
    assert_eq!(
        job.find("unread").await.archived_by.unwrap().kind,
        ActorKind::Daemon
    );
}

#[tokio::test]
async fn a_pin_keeps_its_session_and_the_sessions_above_it() {
    let job = Job::boot().await;
    job.minicode_days(1).await;
    let old = SWEEP - 2 * DAY;
    job.seed("pinned", AppId::MINICODE, None, old, |_| {}).await;
    job.seed("parent", AppId::MINICODE, None, old, |_| {}).await;
    job.seed("child", AppId::MINICODE, Some("parent"), old, |_| {})
        .await;
    job.pin("pinned", AppId::MINICODE).await;
    job.pin("child", AppId::MINICODE).await;
    job.sweep(SWEEP).await;
    for kept in ["pinned", "parent", "child"] {
        assert!(!job.archived(kept).await, "{kept}");
    }
    job.unpin("pinned").await;
    job.unpin("child").await;
    job.sweep(SWEEP + HOUR).await;
    for gone in ["pinned", "parent", "child"] {
        assert!(job.archived(gone).await, "{gone}");
    }
}

#[tokio::test]
async fn live_work_stays_at_any_age() {
    let job = Job::boot().await;
    job.minicode_days(1).await;
    let ancient = SWEEP - 3000 * DAY;
    for (app, prefix, parent) in [
        (AppId::MINICODE, "code", None),
        (MINIBOT_APP, "bot", Some("anchor")),
    ] {
        let edits: [(&str, Edit); 7] = [
            ("running", running),
            ("asking", asking),
            ("queued", queued),
            ("holding", holding),
            ("drafting", drafting),
            ("blank", |value: &mut HostSession| {
                value.session.blocks.clear();
            }),
            ("inbox", inbox_asking),
        ];
        for (name, edit) in edits {
            let id = format!("{prefix}-{name}");
            job.seed(&id, app, parent, ancient, edit).await;
        }
        let live_parent = format!("{prefix}-parent");
        job.seed(&live_parent, app, parent, ancient, |_| {}).await;
        let live_child = format!("{prefix}-live-child");
        job.seed(&live_child, app, Some(&live_parent), ancient, running)
            .await;
    }
    job.sweep(SWEEP).await;
    for prefix in ["code", "bot"] {
        for name in [
            "running",
            "asking",
            "queued",
            "holding",
            "drafting",
            "blank",
            "inbox",
            "parent",
            "live-child",
        ] {
            let id = format!("{prefix}-{name}");
            assert!(!job.archived(&id).await, "{id}");
        }
    }
}

#[tokio::test]
async fn a_parent_past_its_age_takes_its_settled_child() {
    let job = Job::boot().await;
    job.minicode_days(1).await;
    let old = SWEEP - 2 * DAY;
    job.seed("parent", AppId::MINICODE, None, old, |_| {}).await;
    job.seed("child", AppId::MINICODE, Some("parent"), old - 1, |_| {})
        .await;
    job.sweep(SWEEP).await;
    assert!(job.archived("parent").await);
    let child = job.find("child").await;
    assert!(child.archived);
    assert_eq!(child.archived_by.unwrap().kind, ActorKind::Daemon);
}

#[tokio::test]
async fn a_child_with_work_or_recent_activity_keeps_its_parent() {
    let job = Job::boot().await;
    job.minicode_days(3).await;
    let old = SWEEP - 10 * DAY;
    let yesterday = SWEEP - DAY;
    let cases: [(&str, i64, Edit); 4] = [
        ("holding", old, holding),
        ("queued", old, queued),
        ("drafting", old, drafting),
        ("active", yesterday, |_| {}),
    ];
    for (name, at, edit) in cases {
        let parent = format!("parent-{name}");
        job.seed(&parent, AppId::MINICODE, None, old, |_| {}).await;
        let child = format!("child-{name}");
        job.seed(&child, AppId::MINICODE, Some(&parent), at, edit)
            .await;
    }
    job.seed("parent-restored", AppId::MINICODE, None, old, |_| {})
        .await;
    job.seed(
        "child-restored",
        AppId::MINICODE,
        Some("parent-restored"),
        old,
        |_| {},
    )
    .await;
    job.clock.set_ms(yesterday);
    job.update(AppId::MINICODE, "child-restored", true).await;
    job.update(AppId::MINICODE, "child-restored", false).await;

    job.sweep(SWEEP).await;
    for name in ["holding", "queued", "drafting", "active", "restored"] {
        assert!(!job.archived(&format!("parent-{name}")).await, "{name}");
        assert!(!job.archived(&format!("child-{name}")).await, "{name}");
    }
    assert_eq!(job.find("child-holding").await.session.sending.len(), 1);
}

#[tokio::test]
async fn more_candidates_than_the_inbox_holds_all_archive() {
    let job = Job::boot().await;
    job.minicode_days(1).await;
    let count = minicode_harness::api::SIGNAL_CHANNEL_CAPACITY + 1;
    for n in 0..count {
        let at = SWEEP - 2 * DAY - i64::try_from(n).unwrap();
        job.seed(&format!("old-{n}"), AppId::MINICODE, None, at, |_| {})
            .await;
    }
    let spoken = job.engine.create("create-spoken").await;
    job.engine
        .fixture
        .sql(&format!(
            "UPDATE sessions SET updated_at = {}, has_user_message = 1 WHERE id = '{spoken}'",
            SWEEP - 2 * DAY + 1
        ))
        .await;
    job.clock.set_ms(SWEEP);
    tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
    job.engine.send(&spoken, "spoken", "Hello").await.unwrap();
    job.until(&format!("old-{}", count - 1)).await;
    for n in 0..count {
        assert!(job.archived(&format!("old-{n}")).await, "old-{n}");
    }
    assert!(!job.archived(&spoken).await);
}

#[tokio::test]
async fn a_sweep_runs_on_the_first_check_after_the_machine_wakes() {
    let job = Job::boot().await;
    job.minicode_days(1).await;
    job.sweep(SWEEP).await;
    job.seed("dozing", AppId::MINICODE, None, SWEEP - 3 * DAY, |_| {})
        .await;
    job.clock.set_ms(SWEEP + HOUR - 1);
    tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
    barrier(&job.engine).await;
    assert!(!job.archived("dozing").await, "swept before an hour passed");

    job.clock.set_ms(SWEEP + 10 * HOUR);
    job.until("dozing").await;
}

#[tokio::test]
async fn an_unarchived_session_stays_until_its_age_passes_again() {
    let job = Job::boot().await;
    job.minicode_days(2).await;
    job.seed(
        "restored",
        AppId::MINICODE,
        None,
        SWEEP - 3000 * DAY,
        |_| {},
    )
    .await;
    job.clock.set_ms(SWEEP);
    job.update(AppId::MINICODE, "restored", true).await;
    assert!(job.archived("restored").await);
    let restored_at = SWEEP + 5 * HOUR;
    job.clock.set_ms(restored_at);
    job.update(AppId::MINICODE, "restored", false).await;
    let patch = SessionPatch {
        title: Some("Renamed".to_owned()),
        ..SessionPatch::default()
    };
    job.engine
        .core()
        .update_session(AppId::MINICODE, &SessionId("restored".to_owned()), patch)
        .await
        .unwrap();
    job.sweep(restored_at + 2 * DAY - 1).await;
    assert!(!job.archived("restored").await);
    job.sweep(restored_at + 2 * DAY + HOUR).await;
    assert!(job.archived("restored").await);
}

#[tokio::test]
async fn a_user_restoring_a_daemon_archive_keeps_each_restored_member_across_restarts() {
    let job = Job::boot().await;
    job.minicode_days(1).await;
    for (app, prefix, above) in [
        (AppId::MINICODE, "code", None),
        (MINIBOT_APP, "bot", Some("anchor")),
    ] {
        let parent = format!("{prefix}-parent");
        let child = format!("{prefix}-child");
        job.seed(&parent, app, above, SWEEP - 10 * DAY, |_| {})
            .await;
        job.seed(&child, app, Some(&parent), SWEEP - 10 * DAY, |_| {})
            .await;
    }
    job.sweep(SWEEP).await;
    for (app, prefix) in [(AppId::MINICODE, "code"), (MINIBOT_APP, "bot")] {
        let parent = format!("{prefix}-parent");
        assert!(job.archived(&parent).await);
        job.update(app, &parent, false).await;
        job.update(app, &parent, true).await;
        assert!(
            job.archived(&parent).await,
            "manual archive must still work"
        );
        job.update(app, &parent, false).await;
    }
    let fixture = job.engine.stop().await;
    let job = Job::on(fixture, SWEEP + 3000 * DAY, None).await;
    job.sweep(SWEEP + 3000 * DAY + HOUR).await;
    for prefix in ["code", "bot"] {
        for member in ["parent", "child"] {
            let id = format!("{prefix}-{member}");
            assert!(!job.archived(&id).await, "{id} lost its owner's keep");
        }
    }
}

#[tokio::test]
async fn a_kept_child_blocks_its_parents_archive_cascade() {
    let job = Job::boot().await;
    job.minicode_days(1).await;
    job.seed("parent", AppId::MINICODE, None, SWEEP, |_| {})
        .await;
    job.seed(
        "child",
        AppId::MINICODE,
        Some("parent"),
        SWEEP - 10 * DAY,
        |_| {},
    )
    .await;
    job.sweep(SWEEP).await;
    assert!(!job.archived("parent").await);
    assert!(job.archived("child").await);
    job.update(AppId::MINICODE, "parent", true).await;
    job.update(AppId::MINICODE, "parent", false).await;
    job.sweep(SWEEP + 3000 * DAY).await;
    assert!(
        !job.archived("parent").await,
        "parent cascaded over a kept child"
    );
    assert!(!job.archived("child").await);
}

#[tokio::test]
async fn messages_from_users_agents_automations_and_daemon_do_not_permanently_keep_archives() {
    use minicode_kernel::CommandId;
    use minicode_protocol::sessions::{AgentMessage, AgentMessageKind, AutomationSender};
    use minicode_sessions::decide::CommandContext;

    let job = Job::boot().await;
    job.minicode_days(1).await;
    for name in ["user", "agent", "automation", "daemon"] {
        job.seed(name, AppId::MINICODE, None, SWEEP - 10 * DAY, |_| {})
            .await;
    }
    job.sweep(SWEEP).await;
    let restored_at = SWEEP + HOUR;
    job.clock.set_ms(restored_at);
    for (name, actor) in [
        ("user", Actor::user()),
        ("agent", Actor::agent("sender")),
        ("automation", Actor::automation("automation")),
        ("daemon", Actor::daemon()),
    ] {
        assert!(job.archived(name).await);
        let mut ctx = CommandContext::system(CommandId(format!("send-{name}")), AppId::MINICODE);
        ctx.user_origin = actor.is_user();
        if matches!(actor.kind, ActorKind::Agent | ActorKind::Automation) {
            ctx.messages.push(AgentMessage {
                version: 1,
                kind: AgentMessageKind::Task,
                from: actor.session_id.clone().unwrap_or_else(|| name.to_owned()),
                to: name.to_owned(),
                body: "Again".to_owned(),
                automation: actor.automation_id.as_ref().map(|id| AutomationSender {
                    id: id.clone(),
                    name: id.clone(),
                }),
                ..AgentMessage::default()
            });
        }
        job.engine
            .core()
            .command(
                "sessions.send",
                json!({"sessionId": name, "text": "Again"}),
                ctx,
            )
            .await
            .unwrap();
        let restored = job
            .engine
            .until(name, "turn settled", |value| {
                value.status == SessionStatus::Idle && value.session.sending.is_empty()
            })
            .await;
        let Block::User(block) = &**restored.session.blocks.last().unwrap() else {
            panic!("the message must leave a user block");
        };
        assert_eq!(block.actor.as_deref(), Some(&actor));
        assert!(!job.archived(name).await);
    }
    job.sweep(restored_at + DAY - 1).await;
    for name in ["user", "agent", "automation", "daemon"] {
        assert!(!job.archived(name).await, "{name} lost its unarchive age");
    }
    job.sweep(restored_at + DAY + HOUR).await;
    for name in ["user", "agent", "automation", "daemon"] {
        assert!(
            job.archived(name).await,
            "{name} incorrectly gained a permanent keep"
        );
    }
}

struct ActiveOnce {
    db: Mutex<Option<std::path::PathBuf>>,
    session: &'static str,
    at: i64,
}

impl AutoArchiveKeep for ActiveOnce {
    fn kept(
        &self,
        _conn: &Connection,
        _app: AppId,
        _session_ids: &[String],
    ) -> Result<bool, SessionError> {
        if let Some(path) = self.db.lock().unwrap().take() {
            let db = Connection::open(path).unwrap();
            db.busy_timeout(Duration::from_secs(5)).unwrap();
            db.execute(
                "UPDATE sessions SET updated_at = ?1, \
                 body = json_set(body, '$.updatedAt', ?1) WHERE id = ?2",
                rusqlite::params![self.at, self.session],
            )
            .unwrap();
        }
        Ok(false)
    }
}

#[tokio::test]
async fn activity_after_the_sweep_read_keeps_a_candidate() {
    tokio::time::pause();
    let fixture = Fixture::with_agents().await;
    let keep = ActiveOnce {
        db: Mutex::new(Some(fixture.sandbox.root().join("host.db"))),
        session: "second",
        at: SWEEP,
    };
    let job = Job::on(fixture, START, Some(Arc::new(keep))).await;
    job.seed("anchor", MINIBOT_APP, None, START, |_| {}).await;
    job.minicode_days(1).await;
    let old = SWEEP - 3 * DAY;
    job.seed("first", AppId::MINICODE, None, old, |_| {}).await;
    job.seed("second", AppId::MINICODE, None, old + 1, |_| {})
        .await;
    job.sweep(SWEEP).await;
    assert!(job.archived("first").await);
    assert!(!job.archived("second").await);
}

#[tokio::test]
async fn after_a_restart_the_first_sweep_archives_what_is_due() {
    tokio::time::pause();
    let job = Job::on(Fixture::with_agents().await, START, None).await;
    job.minicode_days(1).await;
    job.seed("due", AppId::MINICODE, None, START - 2 * DAY, |_| {})
        .await;
    let fixture = job.engine.stop().await;
    let job = Job::on(fixture, START + 60_000, None).await;
    job.until("due").await;
}

const CHECKED: &str = "sessions.auto_archive.checked";

async fn stopped_with_a_family() -> (Daemon, HostProject, String, String) {
    let mut daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let cwd = daemon.sandbox().root().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let project = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: cwd.to_string_lossy().into_owned(),
            app: None,
        })
        .await
        .unwrap();
    let parent = flow::create(&client, "create-parent", &project).await;
    let child = flow::create(&client, "create-child", &project).await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::SessionsAutoArchiveDaysMinicode,
            value: json!(1),
        })
        .await
        .unwrap();
    drop(client);
    daemon.stop();
    let db = Connection::open(daemon.data("db/host.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let old = jiff::Timestamp::now().as_millisecond() - 2 * DAY;
    db.execute(
        "UPDATE sessions SET has_user_message = 1, updated_at = ?1, \
         body = json_set(body, '$.updatedAt', ?1)",
        [old],
    )
    .unwrap();
    db.execute(
        "UPDATE sessions SET body = json_set(body, '$.session.parentSessionId', ?1) WHERE id = ?2",
        [&parent, &child],
    )
    .unwrap();
    db.execute(
        "INSERT INTO agent_creations (session_id, creator_id, creator_harness, parent_id, kind, \
         depth, may_orchestrate, reports_at_creation) \
         VALUES (?2, ?1, 'claude', ?1, 'attached', 1, 1, 1)",
        [&parent, &child],
    )
    .unwrap();
    (daemon, project, parent, child)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_daemon_archives_at_boot_and_logs_what_it_did() {
    let (mut daemon, project, parent, child) = stopped_with_a_family().await;
    daemon.restart();
    let record = wait_in_folder(&daemon.data("logs"), "sessions.auto_archived", |record| {
        record["session"] == parent.as_str()
    });
    assert_eq!(record["outcome"], "ok", "{record}");
    assert_eq!(record["app"], "minicode", "{record}");
    assert_eq!(record["affected"], 1, "{record}");
    assert!(record.get("title").is_none(), "{record}");
    let client = daemon.connect().await;
    let archived = flow::summary(&client, &project, &child).await;
    assert_eq!(archived.archived_by, Some(Actor::daemon()));
    daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pin_committing_after_the_check_leaves_every_session_untouched() {
    let (mut daemon, project, parent, child) = stopped_with_a_family().await;
    daemon.add_env([("MINICODE_TEST_PAUSE", OsString::from(CHECKED))]);
    daemon.restart();
    let pause = daemon.sandbox().root().join("pause");
    let reached = pause.join(format!("{CHECKED}.reached"));
    tokio::task::spawn_blocking(move || wait_for_file(&reached))
        .await
        .unwrap();
    let client = daemon.connect().await;
    client
        .call::<PinsSet>(PinsSetParams {
            session_id: child.clone(),
            pinned: true,
            app: None,
        })
        .await
        .unwrap();
    std::fs::write(pause.join(format!("{CHECKED}.release")), b"").unwrap();
    flow::command::<SessionsUpdate>(
        &client,
        "barrier",
        json!({ "projectId": project.id, "sessionId": parent, "title": "Barrier" }),
    )
    .await
    .unwrap();
    for id in [&parent, &child] {
        assert!(!flow::summary(&client, &project, id).await.archived, "{id}");
    }
    assert!(
        read_folder(&daemon.data("logs"))
            .iter()
            .all(|record| record["event"] != "sessions.auto_archived"),
        "the refused archive logged"
    );
    daemon.stop();
}
