use super::*;
use crate::inbox::control_tests::{mount_shell, shift_tab_activate, tab_activate};
use crate::settings::flow_tests::{Fixture, until};
use gpui::{TestAppContext, VisualTestContext, px, size};

pub(super) fn pr(
    cx: &mut TestAppContext,
) -> (Entity<detail::InboxDetail>, &mut VisualTestContext, Fixture) {
    let (inbox, cx, fixture) = mount_shell(cx);
    crate::workspace::linked_panels::tests::isolate_surface(
        fixture.workspace(),
        inbox.clone().into(),
        cx,
    );
    let item = inbox.read_with(cx, |inbox, cx| {
        inbox
            .visible(cx)
            .into_iter()
            .find(|item| item.kind == minicode_connection::minicode_protocol::inbox::InboxKind::Pr)
            .expect("PR")
    });
    inbox.update(cx, |inbox, cx| inbox.select(&item, cx));
    minicode_launch::testing::render_frame(cx);
    let detail = inbox.read_with(cx, |inbox, _| inbox.detail().expect("detail").clone());
    until(cx, "details and thread loaded", |cx| {
        detail.read(cx).details().data.is_some() && detail.read(cx).thread().data.is_some()
    });
    (detail, cx, fixture)
}

#[gpui::test]
fn returning_to_pr_code_restarts_the_review_but_selecting_the_active_tab_does_not(
    cx: &mut TestAppContext,
) {
    let (detail, cx, _fixture) = pr(cx);
    tab_activate(cx, "Tab", "Code", "enter");
    until(cx, "PR diff loaded", |cx| {
        detail.read(cx).pr().expect("PR").diff.data.is_some()
    });
    let first = detail.read_with(cx, |detail, _| {
        detail
            .pr()
            .expect("PR")
            .diff
            .data
            .as_ref()
            .expect("diff")
            .files
            .first()
            .expect("first file")
            .path
            .clone()
    });
    let is_open = |cx: &mut VisualTestContext| {
        detail.read_with(cx, |detail, cx| {
            detail.pr().expect("PR").view.read(cx).is_open(&first)
        })
    };
    assert!(is_open(cx));
    tab_activate(cx, "Button", &first, "space");
    assert!(!is_open(cx));
    tab_activate(cx, "Tab", "Code", "enter");
    assert!(
        !is_open(cx),
        "selecting the already active Code tab keeps its current local review state"
    );
    tab_activate(cx, "Tab", "Summary", "space");
    tab_activate(cx, "Tab", "Code", "enter");
    assert!(
        is_open(cx),
        "returning to Code mounts a fresh review with its first file open"
    );
}

#[gpui::test]
fn copying_a_pr_branch_plays_the_copy_cue_only_while_sounds_are_enabled(cx: &mut TestAppContext) {
    use crate::notifications::host::{self, Effects};
    let (_detail, cx, fixture) = pr(cx);
    let played = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = played.clone();
    cx.update(|window, cx| {
        host::install(
            fixture.machine.clone(),
            Effects {
                player: Some(std::rc::Rc::new(move |cue| {
                    heard.borrow_mut().push(format!("{cue:?}"));
                    true
                })),
                ..Effects::silent()
            },
            cx,
        );
        host::attach(fixture.workspace(), window, cx);
    });
    cx.run_until_parked();
    played.borrow_mut().clear();
    tab_activate(cx, "Button", "Copy branch name", "enter");
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().expect("test clipboard").text()),
        Some("ui/sidebar-polish".into())
    );
    assert_eq!(
        &*played.borrow(),
        &["Scan"],
        "copy uses the existing Scan recipe, not a notification cue"
    );
    cx.update(|_, cx| {
        cx.update_global::<crate::settings::remaining::local::Local, _>(|local, _| {
            local.sounds = false
        })
    });
    tab_activate(cx, "Button", "Copied", "space");
    assert_eq!(
        &*played.borrow(),
        &["Scan"],
        "muting sounds suppresses copy feedback without suppressing copying"
    );
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().expect("test clipboard").text()),
        Some("ui/sidebar-polish".into())
    );
}

#[gpui::test]
fn inbox_markdown_opens_web_links_but_does_not_launch_non_web_targets(cx: &mut TestAppContext) {
    let (detail, cx, _fixture) = pr(cx);
    detail.update(cx, |detail, cx| {
        let mut thread = detail.thread.data.clone().expect("thread");
        thread.comments.clear();
        detail.restore_thread(thread);
        detail.description_open = true;
        cx.notify();
    });
    for target in [
        "https://example.invalid/docs",
        "mailto:synthetic@example.invalid",
        "file:///synthetic/inbox.txt",
        "src/main.rs",
        "#heading",
    ] {
        detail.update(cx, |detail, cx| {
            detail.description = detail::rendered(&format!("[Follow this link]({target})"));
            cx.notify();
        });
        cx.update(|_, cx| cx.open_url("https://example.invalid/sentinel"));
        minicode_launch::testing::render_frame(cx);
        let link = cx
            .debug_bounds("markdown-block-0")
            .expect("description link");
        cx.simulate_click(
            gpui::point(link.left() + px(10.), link.center().y),
            gpui::Modifiers::none(),
        );
        cx.run_until_parked();
        assert_eq!(
            cx.opened_url().as_deref(),
            Some(if target.starts_with("https://") {
                target
            } else {
                "https://example.invalid/sentinel"
            }),
            "Inbox has no file-open callback and must not launch {target}"
        );
    }
}

#[gpui::test]
fn inbox_markdown_web_links_are_reachable_by_tab_and_open_with_enter_and_space(
    cx: &mut TestAppContext,
) {
    let (detail, cx, _fixture) = pr(cx);
    detail.update(cx, |detail, cx| {
        let mut thread = detail.thread.data.clone().expect("thread");
        thread.comments.clear();
        detail.restore_thread(thread);
        detail.description_open = true;
        detail.description =
            detail::rendered("[Follow this link](https://example.invalid/keyboard)");
        cx.notify();
    });
    for key in ["enter", "space"] {
        cx.update(|_, cx| cx.open_url("https://example.invalid/sentinel"));
        tab_activate(cx, "Link", "Follow this link", key);
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://example.invalid/keyboard")
        );
    }
}

#[gpui::test]
#[ignore = "audit rows 39-40: returning to cached Hunks emits no inbox.diff request"]
fn tab_expands_the_description_and_requests_full_and_hunk_diff_context(cx: &mut TestAppContext) {
    let (workspace, cx, fixture, session, _) =
        crate::workspace::linked_panels::tests::mount(cx, false);
    let detail = workspace.read_with(cx, |workspace, cx| {
        workspace
            .linked_panel(&session)
            .expect("panel")
            .read(cx)
            .detail()
            .expect("detail")
            .clone()
    });
    let panel = workspace.read_with(cx, |workspace, _| {
        workspace.linked_panel(&session).expect("panel").clone()
    });
    crate::workspace::linked_panels::tests::isolate_surface(&workspace, panel.into(), cx);
    until(cx, "linked details loaded", |cx| {
        detail.read(cx).details().data.is_some()
    });
    detail.update(cx, |detail, cx| {
        assert!(detail.context.panel);
        let body = (0..12)
            .map(|line| format!("Description paragraph {line}.\n\n"))
            .collect::<String>();
        assert!(body.lines().filter(|line| !line.trim().is_empty()).count() > 4);
        detail.details.data.as_mut().expect("details").body = body.clone();
        detail.description = detail::rendered(&body);
        cx.notify();
    });
    tab_activate(cx, "Button", "Show full description", "space");
    assert!(detail.read_with(cx, |detail, _| detail.description_open));
    tab_activate(cx, "Button", "Show less", "enter");
    assert!(!detail.read_with(cx, |detail, _| detail.description_open));
    tab_activate(cx, "Tab", "Code", "enter");
    until(cx, "initial diff", |cx| {
        detail.read(cx).pr().expect("PR").diff.data.is_some()
    });
    for (name, full) in [("Full file", true), ("Hunks", false)] {
        let before = fixture.calls("inbox.diff").len();
        tab_activate(cx, "Button", name, "space");
        until(cx, "diff context requested", |_| {
            fixture.calls("inbox.diff").len() > before
        });
        assert_eq!(
            fixture.calls("inbox.diff").last().expect("request")["params"]["fullContext"],
            full
        );
        until(cx, "diff context loaded", |cx| {
            detail.read(cx).pr().expect("PR").diff.data.is_some()
        });
    }
}

#[gpui::test]
fn tab_replies_cancels_expands_comments_opens_evidence_and_posts(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::inbox::{InboxComment, InboxCommit, InboxThread};
    let (detail, cx, fixture) = pr(cx);
    cx.simulate_resize(size(px(1440.), px(2400.)));
    let created = "2025-01-01T00:00:00Z";
    let body = (0..16)
        .map(|line| format!("Comment paragraph {line}.\n\n"))
        .collect::<String>();
    detail.update(cx, |detail, cx| {
        detail.restore_thread(InboxThread {
            comments: vec![InboxComment {
                id: "keyboard-comment".into(),
                kind: "review_comment".into(),
                author: "Synthetic reviewer".into(),
                author_avatar_url: String::new(),
                body: body.clone(),
                created_at: created.into(),
                url: "https://github.com/synthetic/repo/pull/1#review".into(),
                state: String::new(),
                path: String::new(),
                line: None,
                resolved: false,
                thread_id: "keyboard-thread".into(),
                replies: vec![],
            }],
            commits: vec![InboxCommit {
                oid: "1234567890abcdef".into(),
                message_headline: "Keyboard commit".into(),
                author: "Synthetic contributor".into(),
                committed_date: "2025-01-02T00:00:00Z".into(),
                url: "https://github.com/synthetic/repo/commit/1234567890abcdef".into(),
            }],
            ..InboxThread::default()
        });
        cx.notify();
    });
    shift_tab_activate(cx, "Button", "Reply", "enter");
    assert_eq!(
        detail.read_with(cx, |detail, _| detail
            .reply_to
            .as_ref()
            .map(|target| target.thread_id.clone())),
        Some("keyboard-thread".into())
    );
    shift_tab_activate(cx, "Button", "Cancel reply", "space");
    assert!(detail.read_with(cx, |detail, _| detail.reply_to.is_none()));
    shift_tab_activate(cx, "Button", comments::SHOW_MORE, "enter");
    assert!(detail.read_with(cx, |detail, _| detail.expanded.contains("keyboard-comment")));
    shift_tab_activate(cx, "Button", comments::SHOW_LESS, "space");
    assert!(!detail.read_with(cx, |detail, _| detail.expanded.contains("keyboard-comment")));
    let time = minicode_app_client::rules::inbox::format_relative_time(
        created,
        jiff::Timestamp::now().as_millisecond(),
    );
    shift_tab_activate(cx, "Button", &time, "enter");
    assert_eq!(
        cx.cx.opened_url().as_deref(),
        Some("https://github.com/synthetic/repo/pull/1#review")
    );
    tab_activate(cx, "Button", "Keyboard commit", "space");
    assert_eq!(
        cx.cx.opened_url().as_deref(),
        Some("https://github.com/synthetic/repo/commit/1234567890abcdef")
    );
    detail.update_in(cx, |detail, window, cx| {
        window.focus(&detail.comment.read(cx).focus_handle(cx), cx)
    });
    cx.simulate_input("Keyboard comment");
    tab_activate(cx, "Button", "Comment", "enter");
    until(cx, "comment posted", |_| {
        fixture
            .calls("inbox.comment")
            .iter()
            .any(|frame| frame["params"]["body"] == "Keyboard comment")
    });
}

#[gpui::test]
fn tab_picks_a_gitlab_destination_and_opens_a_related_thread(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount_shell(cx);
    crate::workspace::linked_panels::tests::isolate_surface(
        fixture.workspace(),
        inbox.clone().into(),
        cx,
    );
    inbox.update(cx, |inbox, cx| inbox.set_source(InboxSource::Gitlab, cx));
    until(cx, "GitLab loaded", |cx| !inbox.read(cx).loading);
    let mut item = inbox.read_with(cx, |inbox, cx| {
        inbox
            .visible(cx)
            .into_iter()
            .find(|item| {
                item.kind == minicode_connection::minicode_protocol::inbox::InboxKind::Issue
            })
            .expect("GitLab issue")
    });
    item.project_path.clear();
    inbox.update(cx, |inbox, cx| {
        let row = inbox
            .items
            .iter_mut()
            .find(|row| row.number == item.number && row.provider == item.provider)
            .expect("GitLab todo");
        row.project_path.clear();
        inbox.select(&item, cx);
    });
    minicode_launch::testing::render_frame(cx);
    let detail = inbox.read_with(cx, |inbox, _| inbox.detail().expect("detail").clone());
    let target = detail.read_with(cx, |detail, _| {
        detail.context.projects.last().expect("destination").clone()
    });
    crate::workspace::linked_panels::tests::isolate_surface(
        fixture.workspace(),
        detail.clone().into(),
        cx,
    );
    minicode_launch::testing::render_frame(cx);
    assert!(cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("tree")
            .measurements()
            .into_iter()
            .find(|row| row.control.name == "Choose project")
            .expect("project control")
            .visible()
    }));
    tab_activate(cx, "Button", "Choose project", "enter");
    tab_activate(cx, "ListBoxOption", &target.name, "space");
    assert_eq!(
        detail.read_with(cx, |detail, _| detail.start_project.clone()),
        target.path
    );
    assert!(!detail.read_with(cx, |detail, _| detail.picking_project));
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = opened.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&detail, move |_, event: &detail::DetailEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    detail.update(cx, |detail, cx| {
        detail.set_related(
            vec![detail::RelatedSession {
                id: "keyboard-related".into(),
                title: "Keyboard thread".into(),
                archived: false,
            }],
            cx,
        )
    });
    tab_activate(cx, "Button", "Open thread: Keyboard thread", "enter");
    assert!(opened.borrow().iter().any(
        |event| matches!(event, detail::DetailEvent::OpenSession(id) if id == "keyboard-related")
    ));
}

#[gpui::test]
fn tab_confirms_a_pr_action_and_opens_all_changes_and_one_file(cx: &mut TestAppContext) {
    let (detail, cx, fixture) = pr(cx);
    tab_activate(cx, "Tab", "Code", "enter");
    until(cx, "diff loaded", |cx| {
        detail.read(cx).pr().expect("PR").diff.data.is_some()
    });
    let (file, view) = detail.read_with(cx, |detail, _| {
        let pr = detail.pr().expect("PR");
        (
            pr.diff.data.as_ref().expect("diff").files[0].path.clone(),
            pr.view.clone(),
        )
    });
    detail.update(cx, |detail, cx| {
        detail.context.panel = true;
        cx.notify();
    });
    tab_activate(cx, "Tab", "Summary", "space");
    tab_activate(cx, "Button", "View diff", "enter");
    assert_eq!(
        detail.read_with(cx, |detail, _| detail.pr().expect("PR").tab),
        pr::PrTab::Code
    );
    view.update(cx, |view, cx| view.collapse_all(cx));
    tab_activate(cx, "Tab", "Summary", "enter");
    tab_activate(cx, "Button", &file, "space");
    assert!(view.read_with(cx, |view, _| view.is_open(&file)));
    assert_eq!(
        detail.read_with(cx, |detail, _| detail.pr().expect("PR").tab),
        pr::PrTab::Code
    );
    tab_activate(cx, "Button", "Convert to draft", "enter");
    tab_activate(cx, "Button", "Convert to draft", "space");
    until(cx, "draft action requested", |_| {
        fixture
            .calls("inbox.github.prAction")
            .iter()
            .any(|frame| frame["params"]["action"] == "draft")
    });
}
