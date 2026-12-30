use crate::settings::flow_tests::{Fixture, until};
use gpui::{BorrowAppContext, Entity, Focusable, TestAppContext, VisualTestContext, px, size};
use minicode_app_core::testing::keyboard::{shift_tab_activate, tab_activate};
use minicode_connection::minicode_protocol::inbox::InboxKind;
use minicode_inbox::{Inbox, discussion};

pub(crate) fn mount_shell(
    cx: &mut TestAppContext,
) -> (Entity<Inbox>, &mut VisualTestContext, Fixture) {
    mount_shell_scenario(cx, "demo")
}

fn mount_shell_scenario<'a>(
    cx: &'a mut TestAppContext,
    scenario: &str,
) -> (Entity<Inbox>, &'a mut VisualTestContext, Fixture) {
    let (workspace, cx, fixture) =
        crate::workspace::linked_panels::tests::shell_scenario(cx, scenario);
    workspace.update_in(cx, |workspace, window, cx| workspace.open_inbox(window, cx));
    let inbox = workspace.read_with(cx, |workspace, _| workspace.inbox().expect("Inbox").clone());
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "inbox loaded", |cx| {
        !inbox.read(cx).loading() && inbox.read(cx).has_items()
    });
    (inbox, cx, fixture)
}

#[gpui::test]
fn app_hooks_register_project_logo_and_ui_sound_hooks(cx: &mut TestAppContext) {
    assert!(!cx.read(minicode_app_core::project_mark::has_project_logo_renderer));
    assert!(!cx.read(minicode_app_core::sound::has_ui_sound_player));
    cx.update(crate::app::install_app_hooks);
    assert!(cx.read(minicode_app_core::project_mark::has_project_logo_renderer));
    assert!(cx.read(minicode_app_core::sound::has_ui_sound_player));
}

#[gpui::test]
fn tab_restarts_and_closes_the_ask_conversation(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount_shell(cx);
    let item = inbox.read_with(cx, |inbox, cx| {
        inbox.detail().expect("detail").read(cx).item().clone()
    });
    tab_activate(cx, "Button", "Ask", "enter");
    until(cx, "Ask draft ready", |cx| {
        fixture.workspace().read(cx).ask_draft(&item).is_some()
    });
    let before = fixture.workspace().read_with(cx, |workspace, _| {
        workspace.ask_draft(&item).expect("Ask draft").entity_id()
    });
    shift_tab_activate(cx, "Button", discussion::RESTART, "space");
    until(cx, "Ask draft replaced", |cx| {
        fixture
            .workspace()
            .read(cx)
            .ask_draft(&item)
            .is_some_and(|draft| draft.entity_id() != before)
    });
    shift_tab_activate(cx, "Button", discussion::CLOSE, "enter");
    assert!(inbox.read_with(cx, |inbox, _| inbox.discussion().is_none()));
}

#[gpui::test]
fn tab_sends_an_issue_to_an_agent_and_opens_and_removes_its_card(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount_shell(cx);
    let item = inbox.read_with(cx, |inbox, _| {
        inbox
            .listed()
            .into_iter()
            .find(|item| item.kind == InboxKind::Issue)
            .expect("issue")
    });
    inbox.update(cx, |inbox, cx| inbox.select(&item, cx));
    tab_activate(cx, "Button", "Send to agent", "enter");
    let draft = fixture.workspace().read_with(cx, |workspace, _| {
        workspace.new_session_draft().expect("agent draft").clone()
    });
    let composer = draft.read_with(cx, |draft, _| draft.composer().clone());
    fixture.workspace().update(cx, |workspace, cx| {
        workspace
            .terminals()
            .update(cx, |terminals, cx| terminals.hide(cx))
    });
    cx.update(|window, cx| window.focus(&composer.read(cx).focus_handle(cx), cx));
    let card = composer.read_with(cx, |composer, _| {
        composer
            .inbox_draft()
            .expect("Inbox draft")
            .card
            .clone()
            .expect("card")
    });
    assert_eq!(card.url, item.url);
    tab_activate(cx, "Button", &card.open_label(), "space");
    assert_eq!(cx.cx.opened_url(), Some(item.url));
    tab_activate(cx, "Button", &card.remove_label(), "enter");
    assert!(composer.read_with(cx, |composer, _| {
        composer.inbox_draft().expect("draft").card.is_none()
    }));
}

#[gpui::test]
fn copying_a_pr_branch_plays_the_copy_cue_only_while_sounds_are_enabled(cx: &mut TestAppContext) {
    use crate::notifications::host::{self, Effects};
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
            .find(|item| item.kind == InboxKind::Pr)
            .expect("PR")
    });
    inbox.update(cx, |inbox, cx| inbox.select(&item, cx));
    minicode_launch::testing::render_frame(cx);
    let detail = inbox.read_with(cx, |inbox, _| inbox.detail().expect("detail").clone());
    until(cx, "details and thread loaded", |cx| {
        detail.read(cx).details().data.is_some() && detail.read(cx).thread().data.is_some()
    });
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
        let body = (0..12)
            .map(|line| format!("Description paragraph {line}.\n\n"))
            .collect::<String>();
        assert!(body.lines().filter(|line| !line.trim().is_empty()).count() > 4);
        detail.set_test_description(&body, cx);
    });
    tab_activate(cx, "Button", "Show full description", "space");
    assert!(detail.read_with(cx, |detail, _| detail.description_open()));
    tab_activate(cx, "Button", "Show less", "enter");
    assert!(!detail.read_with(cx, |detail, _| detail.description_open()));
    tab_activate(cx, "Tab", "Code", "enter");
    until(cx, "initial diff", |cx| {
        detail.read(cx).pr().expect("PR").diff.data.is_some()
    });
    let before = fixture.calls("inbox.diff").len();
    tab_activate(cx, "Button", "Full file", "space");
    until(cx, "full diff context requested", |_| {
        fixture.calls("inbox.diff").len() > before
    });
    assert_eq!(
        fixture.calls("inbox.diff").last().expect("request")["params"]["fullContext"],
        true
    );
    until(cx, "full diff context loaded", |cx| {
        let pr = detail.read(cx).pr().expect("PR");
        pr.mode == minicode_inbox::pr::DiffMode::Full && pr.diff.data.is_some()
    });
    let after_full = fixture.calls("inbox.diff").len();
    tab_activate(cx, "Button", "Hunks", "space");
    until(cx, "cached hunks restored", |cx| {
        let pr = detail.read(cx).pr().expect("PR");
        pr.mode == minicode_inbox::pr::DiffMode::Hunks && pr.diff.data.is_some()
    });
    assert_eq!(
        fixture.calls("inbox.diff").len(),
        after_full,
        "returning to Hunks serves the fresh cached panel diff without another inbox.diff call"
    );
}
