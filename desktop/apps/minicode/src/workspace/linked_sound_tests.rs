use super::*;
use crate::notifications::host::{self, Effects};
use crate::settings::flow_tests::until;
use gpui::{BorrowAppContext, TestAppContext};
use minicode_app_core::machine_settings::Data;
use std::{cell::RefCell, rc::Rc};

#[gpui::test]
fn showing_ready_linked_activity_plays_once_per_revision_not_while_settings_hides_it(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, fixture) = crate::workspace::linked_panels::tests::shell(cx);
    let played = Rc::new(RefCell::new(Vec::new()));
    let heard = played.clone();
    let data = cx.update(|window, cx| {
        host::install(
            fixture.machine.clone(),
            Effects {
                player: Some(Rc::new(move |sound| {
                    heard.borrow_mut().push(sound);
                    true
                })),
                ..Effects::silent()
            },
            cx,
        );
        host::attach(&workspace, window, cx);
        Data::shared(fixture.machine.clone(), cx)
    });
    until(cx, "app settings loaded", |cx| data.read(cx).app_loaded);
    let row = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == "session-rich")
            .expect("row")
            .clone()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open(&row, window, cx);
        workspace.open_settings(window, cx);
    });
    let at = super::super::unix_ms();
    workspace.update(cx, |workspace, cx| {
        workspace.linked.cards.insert(
            row.id.clone(),
            UpdateCard {
                kind: WorkItemKind::Pr,
                repo: "synthetic/repo".into(),
                number: 42,
                title: "Synthetic linked activity".into(),
                url: "https://github.com/synthetic/repo/pull/42".into(),
                state: "open".into(),
                since: at - 1,
                updated_at: at,
                status: CardStatus::Ready,
                counts: Default::default(),
                entries: Vec::new(),
                truncated: false,
            },
        );
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    played.borrow_mut().clear();
    assert!(cx.debug_bounds("linked-activity-notice").is_none());
    cx.simulate_keystrokes("escape");
    minicode_launch::testing::render_frame(cx);
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("linked-activity-notice").is_some(),
        "Escape returns to the ready activity card"
    );
    assert_eq!(
        &*played.borrow(),
        &[minicode_notifications::sounds::Sound::Chime]
    );
    minicode_launch::testing::render_frame(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings(window, cx)
    });
    cx.simulate_keystrokes("escape");
    minicode_launch::testing::render_frame(cx);
    cx.run_until_parked();
    assert_eq!(
        played.borrow().len(),
        1,
        "remounting a notice must not replay its revision"
    );
    workspace.update(cx, |workspace, cx| {
        workspace
            .linked
            .cards
            .get_mut(&row.id)
            .expect("card")
            .updated_at += 1;
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    cx.run_until_parked();
    assert_eq!(
        &*played.borrow(),
        &[
            minicode_notifications::sounds::Sound::Chime,
            minicode_notifications::sounds::Sound::Chime
        ]
    );
}

#[gpui::test]
fn linked_activity_cues_obey_category_mute_sound_enablement_and_ready_state(
    cx: &mut TestAppContext,
) {
    use crate::notifications::prefs;
    use crate::settings::{remaining::local::Local, runtime::SettingsRuntime};
    use minicode_app_client::rules::notification_prefs::MuteChange;
    use minicode_app_client::rules::notification_projects::inbox_project;
    use minicode_connection::minicode_protocol::settings::NotificationCategory;
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let played = Rc::new(RefCell::new(Vec::new()));
    let heard = played.clone();
    let preferences = cx.update(|cx| {
        let preferences = prefs::install(fixture.machine.clone(), cx);
        host::install(
            fixture.machine.clone(),
            Effects {
                player: Some(Rc::new(move |sound| {
                    heard.borrow_mut().push(sound);
                    true
                })),
                ..Effects::silent()
            },
            cx,
        );
        preferences
    });
    until(cx, "notification preferences loaded", |cx| {
        preferences.read(cx).loaded()
    });
    let at = super::super::unix_ms();
    let mut card = UpdateCard {
        kind: WorkItemKind::Pr,
        repo: "synthetic/category".into(),
        number: 42,
        title: "Synthetic linked activity".into(),
        url: "https://github.com/synthetic/category/pull/42".into(),
        state: "open".into(),
        since: at - 1,
        updated_at: at,
        status: CardStatus::Ready,
        counts: Default::default(),
        entries: Vec::new(),
        truncated: false,
    };
    let project = inbox_project("github", &card.repo, &card.url, None);
    preferences.update(cx, |preferences, cx| {
        preferences.set_category(&project.id, NotificationCategory::PullRequests, false, cx)
    });
    assert!(!cx.update(|cx| host::announce_linked_activity("synthetic-session", &card, cx)));
    card.repo = "synthetic/muted".into();
    card.url = "https://github.com/synthetic/muted/pull/42".into();
    let project = inbox_project("github", &card.repo, &card.url, None);
    preferences.update(cx, |preferences, cx| {
        preferences.mute(&[project.id], MuteChange::Forever, cx)
    });
    assert!(!cx.update(|cx| host::announce_linked_activity("synthetic-session", &card, cx)));
    card.repo = "synthetic/sounds".into();
    card.url = "https://github.com/synthetic/sounds/pull/42".into();
    cx.update(|cx| cx.update_global::<Local, _>(|local, _| local.sounds = false));
    assert!(!cx.update(|cx| host::announce_linked_activity("synthetic-session", &card, cx)));
    cx.update(|cx| cx.update_global::<Local, _>(|local, _| local.sounds = true));
    assert!(
        !cx.update(|cx| host::announce_linked_activity("synthetic-session", &card, cx)),
        "enabling sounds must not replay an already announced revision"
    );
    card.repo = "synthetic/old".into();
    card.url = "https://github.com/synthetic/old/pull/42".into();
    cx.update(|cx| {
        cx.global::<SettingsRuntime>()
            .store
            .borrow_mut()
            .set(host::SOUNDS_ENABLED_AT, &(at + 1).to_string())
            .expect("synthetic preference")
    });
    assert!(!cx.update(|cx| host::announce_linked_activity("synthetic-session", &card, cx)));
    card.updated_at = at + 1;
    card.status = CardStatus::Loading;
    assert!(!cx.update(|cx| host::announce_linked_activity("synthetic-session", &card, cx)));
    card.status = CardStatus::Error;
    assert!(!cx.update(|cx| host::announce_linked_activity("synthetic-session", &card, cx)));
    assert!(played.borrow().is_empty());
    card.status = CardStatus::Ready;
    assert!(cx.update(|cx| host::announce_linked_activity("synthetic-session", &card, cx)));
    assert_eq!(
        &*played.borrow(),
        &[minicode_notifications::sounds::Sound::Chime]
    );
}
