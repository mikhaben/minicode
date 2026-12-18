use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{AppContext, TestAppContext};
use minicode_connection::minicode_protocol::common::ForgeId;
use minicode_connection::minicode_protocol::inbox::{
    self, CheckState, GithubCheck, GithubChecks, InboxItem,
};
use minicode_ui::feed_links::{
    RUNNING_REFRESH, STATUS_READS_AT_ONCE, StatusRead, request_status, work_item_status,
};
use minicode_ui::markdown::{LinkStatus, LinkTone};
use serde_json::json;
use std::{rc::Rc, time::Duration};

const PR: &str = "https://github.com/minicode/minicode/pull/42";

struct Sent<'a> {
    fixture: &'a Fixture,
    method: &'static str,
    before: usize,
}

impl<'a> Sent<'a> {
    fn since_now(fixture: &'a Fixture, method: &'static str) -> Self {
        Self {
            fixture,
            method,
            before: fixture.calls(method).len(),
        }
    }

    fn count(&self) -> usize {
        self.fixture.calls(self.method).len() - self.before
    }
}

fn item(pr: bool, state: &str, draft: bool, reason: Option<&str>) -> InboxItem {
    InboxItem {
        provider: ForgeId::new("github"),
        kind: if pr {
            inbox::InboxKind::Pr
        } else {
            inbox::InboxKind::Issue
        },
        number: 7,
        title: "Synthetic".into(),
        url: "https://github.com/synthetic/repo/pull/7".into(),
        state: state.into(),
        updated_at: "2026-11-11T12:00:00Z".into(),
        labels: Vec::new(),
        assignees: Vec::new(),
        draft,
        repo: "synthetic/repo".into(),
        project_path: "/synthetic".into(),
        state_reason: reason.map(str::to_owned),
        created_at: None,
        attention_reason: None,
        unread: None,
        notification_id: None,
        author: None,
        author_bot: None,
    }
}

fn checks(states: &[CheckState]) -> GithubChecks {
    GithubChecks {
        head_oid: "synthetic-head".into(),
        checks: states
            .iter()
            .map(|state| GithubCheck {
                name: "Synthetic".into(),
                workflow: "CI".into(),
                state: *state,
                url: None,
                started_at: None,
                completed_at: None,
            })
            .collect(),
    }
}

fn tone(pr: bool, item: &InboxItem, checks: Option<&GithubChecks>) -> Option<LinkTone> {
    work_item_status(pr, item, checks).map(|status| status.tone)
}

#[test]
fn each_work_item_state_names_its_badge_tone() {
    use CheckState::{Fail, Pass, Pending};
    let open = item(true, "open", false, None);
    assert_eq!(
        tone(true, &item(true, "merged", false, None), None),
        Some(LinkTone::Merged)
    );
    assert_eq!(
        tone(true, &item(true, "closed", false, None), None),
        Some(LinkTone::Closed)
    );
    assert_eq!(tone(true, &open, None), Some(LinkTone::Open));
    assert_eq!(
        tone(true, &open, Some(&checks(&[Pass, Pass]))),
        Some(LinkTone::Open)
    );
    assert_eq!(
        tone(true, &item(true, "open", true, None), None),
        Some(LinkTone::Draft)
    );
    assert_eq!(
        tone(true, &open, Some(&checks(&[Pass, Pending]))),
        Some(LinkTone::Running),
        "a pending check makes the badge live"
    );
    assert_eq!(
        tone(true, &open, Some(&checks(&[Pass, Fail]))),
        Some(LinkTone::Failed)
    );
    assert_eq!(
        tone(true, &open, Some(&checks(&[Fail, Pending]))),
        Some(LinkTone::Running),
        "checks still running outrank a failure until they settle"
    );
    assert_eq!(
        tone(false, &item(false, "open", false, None), None),
        Some(LinkTone::Open)
    );
    assert_eq!(
        tone(
            false,
            &item(false, "closed", false, Some("completed")),
            None
        ),
        Some(LinkTone::Merged)
    );
    assert_eq!(
        tone(
            false,
            &item(false, "closed", false, Some("not_planned")),
            None
        ),
        Some(LinkTone::Draft)
    );
    assert_eq!(tone(true, &item(true, "locked", false, None), None), None);
}

fn preview(
    url: &str,
    reads: &StatusReads,
    fixture: &Fixture,
    cx: &mut TestAppContext,
) -> Entity<GithubPreview> {
    let linked = minicode_display::github::parse_github_work_item_url(url).expect("work item");
    cx.new(|cx| {
        GithubPreview::new(
            linked,
            "/tmp/p1".into(),
            fixture.machine.clone(),
            reads.clone(),
            cx,
        )
    })
}

#[gpui::test]
fn a_fifth_status_read_waits_until_one_of_the_four_running_finishes(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    faults.send(json!({ "action": "hold", "method": "inbox.item" }));
    let items = Sent::since_now(&fixture, "inbox.item");
    let reads = StatusReads::default();
    let previews: Vec<_> = (1..=6)
        .map(|number| {
            preview(
                &format!("https://github.com/minicode/minicode/pull/{number}"),
                &reads,
                &fixture,
                cx,
            )
        })
        .collect();
    cx.update(|cx| {
        for preview in &previews {
            request_status(preview, cx);
        }
    });
    until(cx, "four status reads are sent", |_| {
        items.count() == STATUS_READS_AT_ONCE
    });
    cx.run_until_parked();
    assert_eq!(
        items.count(),
        STATUS_READS_AT_ONCE,
        "the fifth and sixth reads wait for a slot"
    );
    assert_eq!(reads.reading(), STATUS_READS_AT_ONCE);
    for waiting in &previews[STATUS_READS_AT_ONCE..] {
        assert_eq!(
            waiting.read_with(cx, |preview, _| preview.test_status_read()),
            StatusRead::Queued
        );
    }
    faults.send(json!({ "action": "release", "method": "inbox.item" }));
    until(cx, "the queued reads start as slots free", |_| {
        items.count() == previews.len()
    });
    until(cx, "every slot is returned", |_| reads.reading() == 0);
}

#[gpui::test]
fn a_link_seen_again_and_again_reads_its_status_once(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (items, checks) = (
        Sent::since_now(&fixture, "inbox.item"),
        Sent::since_now(&fixture, "inbox.github.prChecks"),
    );
    let reads = StatusReads::default();
    let preview = preview(PR, &reads, &fixture, cx);
    cx.update(|cx| {
        request_status(&preview, cx);
        request_status(&preview, cx);
    });
    until(cx, "the open pull request's status arrives", |cx| {
        preview.read(cx).link_status().is_some()
    });
    cx.update(|cx| request_status(&preview, cx));
    cx.run_until_parked();
    assert_eq!(
        preview.read_with(cx, |preview, _| preview.link_status()),
        Some(LinkStatus {
            tone: LinkTone::Open
        })
    );
    assert_eq!(items.count(), 1);
    assert_eq!(checks.count(), 1);
}

#[gpui::test]
fn a_running_badge_reads_again_thirty_seconds_later_only_once_seen_and_then_settles(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let items = Sent::since_now(&fixture, "inbox.item");
    let reads = StatusReads::default();
    let preview = preview(PR, &reads, &fixture, cx);
    let running = Some(LinkStatus {
        tone: LinkTone::Running,
    });
    preview.update(cx, |preview, cx| preview.test_settle_status(running, cx));
    cx.executor()
        .advance_clock(RUNNING_REFRESH - Duration::from_secs(1));
    cx.run_until_parked();
    assert!(!preview.read_with(cx, |preview, _| preview.wants_status()));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(
        preview.read_with(cx, |preview, _| preview.wants_status()),
        "thirty seconds after loading, a running status is due"
    );
    assert_eq!(
        preview.read_with(cx, |preview, _| preview.link_status()),
        running,
        "the badge keeps its last state until the next read"
    );
    assert_eq!(
        items.count(),
        0,
        "a due status waits until its link is seen"
    );
    cx.update(|cx| request_status(&preview, cx));
    until(cx, "the refreshed status settles", |cx| {
        preview.read(cx).link_status()
            == Some(LinkStatus {
                tone: LinkTone::Open,
            })
    });
    assert_eq!(items.count(), 1);
    assert!(
        preview.read_with(cx, |preview, _| !preview.test_refreshing()),
        "a settled badge schedules no further reads"
    );
}

#[cfg(target_os = "macos")]
mod capture {
    use super::*;
    use crate::machine::Machine;
    use gpui::{IntoElement, ParentElement, Render, Styled, div, px};

    struct Badges {
        links: Rc<ReplyLinks>,
    }

    const BADGES: &str = "- Open: [PR #2007](https://github.com/zeroh/platform/pull/2007)\n\
    - Draft: [PR #2011](https://github.com/zeroh/platform/pull/2011)\n\
    - Merged: [#1987](https://github.com/zeroh/platform/pull/1987)\n\
    - Closed: [#1975](https://github.com/zeroh/platform/pull/1975)\n\
    - Failed: [PR #2003](https://github.com/zeroh/platform/pull/2003)\n\
    - Running: [PR #2010](https://github.com/zeroh/platform/pull/2010)\n\
    - Unknown: [issue #1994](https://github.com/zeroh/platform/issues/1994)\n\
    - Web: [Azure's price sheet](https://azure.example.invalid/pricing)\n";

    impl Badges {
        fn new(machine: Machine, cx: &mut gpui::Context<Self>) -> Self {
            let links = Rc::new(ReplyLinks::default());
            let reads = StatusReads::default();
            for (number, kind, tone) in [
                (2007, "pull", Some(LinkTone::Open)),
                (2011, "pull", Some(LinkTone::Draft)),
                (1987, "pull", Some(LinkTone::Merged)),
                (1975, "pull", Some(LinkTone::Closed)),
                (2003, "pull", Some(LinkTone::Failed)),
                (2010, "pull", Some(LinkTone::Running)),
                (1994, "issues", None),
            ] {
                let url = format!("https://github.com/zeroh/platform/{kind}/{number}");
                let linked =
                    minicode_display::github::parse_github_work_item_url(&url).expect("work item");
                let preview = cx.new(|cx| {
                    let mut preview = GithubPreview::new(
                        linked,
                        "/synthetic".into(),
                        machine.clone(),
                        reads.clone(),
                        cx,
                    );
                    preview.test_set_status(tone.map(|tone| LinkStatus { tone }));
                    preview
                });
                links.insert(url, preview);
            }
            Self { links }
        }
    }

    impl Render for Badges {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let theme = *minicode_ui::theme(cx);
            div()
                .size_full()
                .p(px(24.))
                .bg(theme.bg)
                .text_color(theme.text_secondary)
                .child(
                    minicode_ui::markdown::Markdown::new(
                        "orbit-reference-badges",
                        minicode_markdown::Document::new(BADGES).blocks().to_vec(),
                        crate::transcript::reply_look(&theme, cx),
                    )
                    .link_references(self.links.clone()),
                )
        }
    }

    #[test]
    #[ignore = "off-screen capture of the reference status badges; ORBIT_CAPTURE_OUT saves the frame"]
    fn capture_orbit_reference_badges() {
        let runtime = minicode_connection::runtime().expect("isolated runtime");
        let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
        let data = tempfile::tempdir().expect("isolated preferences");
        capture.app().update(|cx| {
            crate::settings::runtime::init(data.path(), cx);
            minicode_ui::screenshot::enter_capture_mode(cx);
        });
        let machines = capture.app().new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let machine = Machine {
            machines,
            id: minicode_connection::machines::MachineId("synthetic".into()),
        };
        capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
            Badges::new(machine, cx)
        });
        capture.settle("reference badges");
        if let Some(dir) = std::env::var_os("ORBIT_CAPTURE_OUT").map(std::path::PathBuf::from) {
            std::fs::create_dir_all(&dir).expect("capture folder");
            capture.save_png(&dir.join("orbit-reference-badges.png"));
        }
    }
}
