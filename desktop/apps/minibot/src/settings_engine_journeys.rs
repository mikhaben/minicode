use std::time::Instant;

use gpui::{Entity, TestAppContext, VisualTestContext};
use minibot_native::settings::Page;

use super::SettingsHost;
use super::journeys::{WAIT, click, drawn, escape, settings_on, until_drawn};

fn until(cx: &mut VisualTestContext, what: &str, done: impl Fn(&mut VisualTestContext) -> bool) {
    let started = Instant::now();
    while !done(cx) {
        assert!(started.elapsed() < WAIT, "{what} within {WAIT:?}");
        cx.run_until_parked();
        std::thread::yield_now();
    }
}

fn pinned_default(host: &Entity<SettingsHost>, cx: &mut VisualTestContext) -> bool {
    host.read_with(cx, |host, cx| host.pinned(cx).is_some())
}

#[gpui::test]
fn use_last_used_hides_the_default_row_and_turning_it_off_pins_minis_model(
    cx: &mut TestAppContext,
) {
    let (host, cx, _held) = settings_on(cx, Page::Engine);
    until_drawn(cx, "use-last-used");
    assert!(
        !drawn(cx, "engine-model"),
        "reusing the last model shows no default model row"
    );
    assert!(
        !drawn(cx, "engine-effort"),
        "effort is part of the model row, not a row of its own"
    );
    click(cx, "use-last-used");
    until_drawn(cx, "engine-model");
    let (pinned, home) = host.read_with(cx, |host, cx| {
        (
            host.pinned(cx),
            host.live
                .read(cx)
                .home
                .as_ref()
                .map(|home| (home.session.harness, home.session.model.clone())),
        )
    });
    let pinned = pinned.expect("turning Use last used off fixes a default model");
    assert_eq!(Some((pinned.harness, pinned.model)), home);
    click(cx, "use-last-used");
    until(cx, "the fixed default is cleared", |cx| {
        !pinned_default(&host, cx)
    });
    assert!(!drawn(cx, "engine-model"));
}

#[gpui::test]
fn the_default_model_row_opens_the_model_card_and_its_harness_browser(cx: &mut TestAppContext) {
    let (host, cx, _held) = settings_on(cx, Page::Engine);
    until_drawn(cx, "use-last-used");
    click(cx, "use-last-used");
    click(cx, "engine-model");
    until_drawn(cx, "engine-model-model-card");
    assert!(
        !drawn(cx, "engine-model-model-browser"),
        "the card opens first, like Minicode's composer card"
    );
    click(cx, "engine-model-card-model");
    until_drawn(cx, "engine-model-model-browser");
    let harness = host.read_with(cx, |host, cx| {
        host.live
            .read(cx)
            .home
            .as_ref()
            .map(|home| home.session.harness.to_string())
            .expect("a home session")
    });
    assert!(
        drawn(cx, &format!("engine-model-tab-{harness}")),
        "models are grouped by harness"
    );
    assert!(
        !drawn(cx, "model-favorites"),
        "MiniBot has no favorites tab"
    );
}

#[gpui::test]
fn escape_closes_an_open_engine_model_card_before_settings(cx: &mut TestAppContext) {
    let (_host, cx, _held) = settings_on(cx, Page::Engine);
    until_drawn(cx, "use-last-used");
    click(cx, "use-last-used");
    click(cx, "engine-model");
    until_drawn(cx, "engine-model-model-card");
    escape(cx);
    assert!(!drawn(cx, "engine-model-model-card"));
    assert!(
        drawn(cx, "settings-close"),
        "the first Escape closes only the card"
    );
    escape(cx);
    assert!(!drawn(cx, "settings-close"));
}

#[gpui::test]
fn the_in_chat_model_picker_toggle_lives_in_engine_and_saves_on_this_device(
    cx: &mut TestAppContext,
) {
    let (host, cx, _held) = settings_on(cx, Page::Engine);
    until_drawn(cx, "show-model-picker");
    click(cx, "show-model-picker");
    until(cx, "the device preference is saved", |cx| {
        host.read_with(cx, |host, cx| {
            host.screen.as_ref().is_some_and(|screen| {
                !screen
                    .read(cx)
                    .settings
                    .read(cx)
                    .preferences
                    .show_model_picker
            })
        })
    });
}

#[gpui::test]
fn a_backup_row_opens_the_same_model_card(cx: &mut TestAppContext) {
    use minibot_native::settings::engine::EngineEvent;
    let (host, cx, _held) = settings_on(cx, Page::Engine);
    until_drawn(cx, "use-last-used");
    let engine = host.read_with(cx, |host, cx| {
        host.screen
            .as_ref()
            .expect("Settings session")
            .read(cx)
            .engine
            .clone()
    });
    let (harness, model) = host.read_with(cx, |host, cx| {
        host.live
            .read(cx)
            .home
            .as_ref()
            .map(|home| (home.session.harness, home.session.model.clone()))
            .expect("a home session")
    });
    let backup = minicode_connection::minicode_protocol::settings::FallbackModel {
        harness,
        model,
        model_settings: Default::default(),
    };
    engine.update(cx, |_, cx| cx.emit(EngineEvent::Backups(vec![backup])));
    until(cx, "the backup is saved", |cx| {
        engine.read_with(cx, |engine, _| {
            engine.backups.len() == 1 && !engine.backups_saving
        })
    });
    click(cx, "backup-0");
    until_drawn(cx, "backup-0-model-card");
    assert!(
        !drawn(cx, "backup-actions"),
        "the row opens the model card, not the actions"
    );
}
