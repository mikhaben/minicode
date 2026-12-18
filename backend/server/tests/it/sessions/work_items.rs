use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_forges::forge::{EventWords, ItemLinks};
use minicode_forges::{CodeHost, Forge, ForgeDescriptor, Forges, WorkItemSource};
use minicode_harness::api::{
    Admission, HarnessEvent, HarnessSignal, TextRunSignal, TextRunSpec, TurnOutcome,
};
use minicode_kernel::Clock;
use minicode_kernel::SessionId;
use minicode_protocol::AppId;
use minicode_protocol::ForgeId;
use minicode_protocol::automations::AutomationTriggerKind;
use minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};
use minicode_sessions::metadata::SessionPatch;
use minicode_testkit::{ScriptStep, ScriptedHarness, TextStep};
use minicode_transcript::session_title::WorkItemHint;
use minicode_transcript::session_title::WorkItemHintKind;
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use super::{Engine, Fixture, Wiring};
use crate::support::test_module::WAIT;

const NAMED: &str = r#"{"title":"Fix login redirect","workItem":{"kind":"issue","number":12}}"#;

const MESSAGE: &str = "Fix the login redirect from issue 12";

const GENERATED: &str = "claude · Fix login redirect";

fn item(repo: &str, number: u64) -> LinkedWorkItem {
    LinkedWorkItem {
        kind: WorkItemKind::Issue,
        repo: repo.to_owned(),
        number,
        url: format!("https://github.com/{repo}/issues/{number}"),
    }
}

fn harness() -> ScriptedHarness {
    let turn = vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }),
    ];
    let spec = TextRunSpec {
        timeout: Duration::from_secs(45),
        threads: true,
        default_model: Some("claude-haiku-4-5".to_owned()),
        borrowable: true,
        model_pick: None,
    };
    let answer = vec![
        TextStep::Emit(TextRunSignal::Event(HarnessEvent::MessageDelta {
            text: NAMED.into(),
        })),
        TextStep::Return(Ok(NAMED.to_owned())),
    ];
    ScriptedHarness::new(turn).with_text_runs(spec, answer)
}

struct Finder {
    descriptor: ForgeDescriptor,
    asked: mpsc::UnboundedSender<(String, Option<WorkItemHint>)>,
    release: Arc<Semaphore>,
}

impl Forge for Finder {
    fn descriptor(&self) -> &ForgeDescriptor {
        &self.descriptor
    }

    fn tracker(&self) -> Option<&dyn WorkItemSource> {
        None
    }

    fn code_host(&self) -> Option<&dyn CodeHost> {
        None
    }

    fn links(&self) -> Option<&dyn ItemLinks> {
        Some(self)
    }
}

impl ItemLinks for Finder {
    fn parse_url(&self, text: &str) -> Option<LinkedWorkItem> {
        let rest = text.strip_prefix("https://github.com/")?;
        let parts: Vec<&str> = rest.split('/').collect();
        let [owner, repo, "issues", number] = parts[..] else {
            return None;
        };
        Some(item(&format!("{owner}/{repo}"), number.parse().ok()?))
    }

    fn url(&self, repo: &str, _kind: WorkItemKind, number: u64) -> String {
        format!("https://github.com/{repo}/issues/{number}")
    }

    fn link<'a>(
        &'a self,
        message: &'a str,
        _cwd: &'a Path,
        hint: Option<WorkItemHint>,
    ) -> BoxFuture<'a, Option<LinkedWorkItem>> {
        async move {
            let _ = self.asked.send((message.to_owned(), hint));
            let _permit = self.release.acquire().await.ok()?;
            Some(item("acme/app", 12))
        }
        .boxed()
    }
}

async fn engine(
    permits: usize,
) -> (
    Engine,
    mpsc::UnboundedReceiver<(String, Option<WorkItemHint>)>,
    Arc<Semaphore>,
) {
    let (asked, requests) = mpsc::unbounded_channel();
    let release = Arc::new(Semaphore::new(permits));
    let finder = Finder {
        descriptor: ForgeDescriptor {
            id: ForgeId::new("finder"),
            label: "Finder",
            short_label: "Finder",
            caps: Default::default(),
            events: EventWords {
                trigger: AutomationTriggerKind::Unknown,
                issue: None,
                pr: None,
                draft_pr: None,
                review_requested: None,
                assigned_to_me: None,
                pr_noun: "pull request",
            },
        },
        asked,
        release: Arc::clone(&release),
    };
    let wiring = Wiring {
        forges: Some(Forges::new(
            vec![Arc::new(finder)],
            CancellationToken::new(),
        )),
        ..Wiring::default()
    };
    let engine = Engine::wired(Fixture::new().await, harness(), Clock::system(), wiring).await;
    (engine, requests, release)
}

async fn asked(
    requests: &mut mpsc::UnboundedReceiver<(String, Option<WorkItemHint>)>,
) -> (String, Option<WorkItemHint>) {
    tokio::time::timeout(WAIT, requests.recv())
        .await
        .expect("the finder was asked")
        .expect("the finder lives")
}

#[tokio::test]
async fn a_first_turn_links_the_item_its_title_run_saw() {
    let (engine, mut requests, _release) = engine(1).await;
    let session = engine.create("create-1").await;
    engine.send(&session, "send-1", MESSAGE).await.unwrap();
    let (message, hint) = asked(&mut requests).await;
    assert_eq!(message, MESSAGE);
    assert_eq!(
        hint,
        Some(WorkItemHint {
            kind: WorkItemHintKind::Issue,
            number: 12
        })
    );
    let named = engine
        .until(&session, "the generated title and link", |value| {
            value.session.linked_work_item.is_some() && value.session.title == GENERATED
        })
        .await;
    assert_eq!(named.session.linked_work_item, Some(item("acme/app", 12)));
}

#[tokio::test]
async fn an_item_the_person_linked_meanwhile_stays() {
    let (engine, mut requests, release) = engine(0).await;
    let session = engine.create("create-1").await;
    engine.send(&session, "send-1", MESSAGE).await.unwrap();
    asked(&mut requests).await;
    let theirs = item("acme/other", 7);
    let patch = SessionPatch {
        linked_work_item: Some(Some(theirs.clone())),
        ..SessionPatch::default()
    };
    engine
        .core()
        .update_session(AppId::MINICODE, &SessionId(session.clone()), patch)
        .await
        .unwrap();
    release.add_permits(1);
    let named = engine
        .until(&session, "the generated title", |value| {
            value.session.title == GENERATED
        })
        .await;
    assert_eq!(named.session.linked_work_item, Some(theirs));
}

#[tokio::test]
async fn a_title_the_person_set_meanwhile_stays_and_the_link_lands() {
    let (engine, mut requests, release) = engine(0).await;
    let session = engine.create("create-1").await;
    engine.send(&session, "send-1", MESSAGE).await.unwrap();
    asked(&mut requests).await;
    let patch = SessionPatch {
        title: Some("My own title".to_owned()),
        ..SessionPatch::default()
    };
    engine
        .core()
        .update_session(AppId::MINICODE, &SessionId(session.clone()), patch)
        .await
        .unwrap();
    release.add_permits(1);
    let named = engine
        .until(&session, "the link", |value| {
            value.session.linked_work_item.is_some()
        })
        .await;
    assert_eq!(named.session.title, "My own title");
    assert_eq!(named.session.linked_work_item, Some(item("acme/app", 12)));
}
