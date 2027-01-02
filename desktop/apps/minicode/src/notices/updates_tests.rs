use super::*;
use gpui::TestAppContext;
use minicode_connection::machines::Machines;

fn setup(cx: &mut TestAppContext) -> (Entity<Updates>, tokio::runtime::Runtime) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let machine = Machine {
        machines,
        id: MachineId::local(),
    };
    let data = cx.new(|cx| Data::new(machine.clone(), cx));
    (cx.new(|cx| Updates::new(machine, data, cx)), runtime)
}
fn binary(version: &str) -> ProviderBinary {
    ProviderBinary {
        path: "/synthetic/cli".into(),
        version: Some(version.into()),
        error: None,
        data_folder: None,
    }
}
fn update(harness: &str) -> Update {
    Update {
        harness: HarnessId::new(harness),
        installed: "1.0.0".into(),
        latest: "2.0.0".into(),
        noticed: true,
    }
}

struct Host(Entity<Updates>);
impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().root_type().w(px(340.)).child(self.0.clone())
    }
}

#[gpui::test]
fn the_update_all_header_action_is_unfilled_at_reacts_metrics(cx: &mut TestAppContext) {
    cx.update(|cx| crate::settings::appearance::Preferences::default().apply(cx));
    let (view, _runtime) = setup(cx);
    view.update(cx, |view, _| {
        view.updates = vec![update("claude"), update("codex")]
    });
    let (_, cx) = cx.add_window_view(|_, _| Host(view));
    cx.run_until_parked();
    let button = cx.debug_bounds("update-all-harnesses").expect("Update all");
    assert_eq!(button.size.height, px(24.5));
    let fills = cx.update(|window, _| {
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                let scale = window.scale_factor();
                let origin = gpui::point(
                    px(quad.bounds.origin.x.0 / scale),
                    px(quad.bounds.origin.y.0 / scale),
                );
                button.contains(&origin)
                    && quad.background.as_solid().is_some_and(|color| color.a > 0.)
                    && quad.bounds.size.width.0 / scale > f32::from(button.size.width) - 1.
            })
            .count()
    });
    assert_eq!(fills, 0, "header action has no resting button fill");
}

#[gpui::test]
fn a_running_harness_update_draws_the_busy_indicator(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        cx.set_reduce_motion(true);
    });
    let (view, _runtime) = setup(cx);
    view.update(cx, |view, _| {
        view.updates = vec![update("claude")];
        view.rows
            .insert(HarnessId::new("claude"), RowState::Updating);
    });
    let (_, cx) = cx.add_window_view(|_, _| Host(view));
    cx.run_until_parked();
    assert!(cx.debug_bounds("harness-update-loading-claude").is_some());
}

#[gpui::test]
fn a_successful_updater_that_leaves_the_old_version_offers_retry_instead_of_success(
    cx: &mut TestAppContext,
) {
    let (view, _runtime) = setup(cx);
    view.update(cx,|view,cx|{
        view.updates=vec![update("claude")];
        view.completed(HarnessId::new("claude"),Ok(binary("1.0.0")),cx);
        assert!(matches!(view.rows.get(&HarnessId::new("claude")),Some(RowState::Failed(error)) if error=="Still on 1.0.0 after updating."));
        assert!(view._closing.is_none());
        assert!(view.visible());
    });
}
#[gpui::test]
fn a_finished_update_keeps_its_ending_orb_until_the_orb_has_faded(cx: &mut TestAppContext) {
    let (view, _runtime) = setup(cx);
    let claude = HarnessId::new("claude");
    let codex = HarnessId::new("codex");
    view.update(cx, |view, cx| {
        view.updates = vec![update("claude"), update("codex")];
        view.orbs.entry(claude).or_default();
        view.orbs.entry(codex).or_default();
        view.completed(claude, Ok(binary("2.0.0")), cx);
        view.completed(codex, Err(CommandError::Protocol("synthetic".into())), cx);
    });
    let after = |cx: &mut TestAppContext, seconds: f64| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs_f64(seconds));
        cx.run_until_parked();
    };
    after(cx, UPDATE_FAILED_GONE - 0.05);
    view.read_with(cx, |view, _| {
        assert!(view.orbs.contains_key(&codex), "the cross is still fading");
    });
    after(cx, 0.1);
    view.read_with(cx, |view, _| {
        assert!(!view.orbs.contains_key(&codex), "the faded cross leaves");
        assert!(view.orbs.contains_key(&claude), "the check is still fading");
    });
    after(cx, UPDATED_GONE - UPDATE_FAILED_GONE);
    view.read_with(cx, |view, _| {
        assert!(!view.orbs.contains_key(&claude), "the faded check leaves");
    });
}

#[gpui::test]
fn partial_updates_stay_until_all_versions_are_verified_then_close_after_four_seconds(
    cx: &mut TestAppContext,
) {
    let (view, _runtime) = setup(cx);
    view.update(cx, |view, cx| {
        view.updates = vec![update("claude"), update("codex")];
        view.completed(HarnessId::new("claude"), Ok(binary("2.0.0")), cx);
        assert!(view._closing.is_none());
        view.completed(HarnessId::new("codex"), Ok(binary("2.1.0")), cx);
        assert_eq!(view.closing_in, 4);
    });
    cx.run_until_parked();
    for left in [3, 2, 1, 0] {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.closing_in, left);
            assert_eq!(view.visible(), left != 0);
        });
    }
}

#[gpui::test]
fn dismissing_the_notice_keeps_the_update_available_to_settings(cx: &mut TestAppContext) {
    cx.update(|cx| crate::settings::appearance::Preferences::default().apply(cx));
    let (view, _runtime) = setup(cx);
    let (claude, codex) = (HarnessId::new("claude"), HarnessId::new("codex"));
    view.update(cx, |view, cx| {
        view.updates = vec![update("claude"), update("codex")];
        view.completed(codex, Ok(binary("2.0.0")), cx);
        view.dismiss(cx);
        assert!(!view.visible());
    });
    cx.update(|cx| {
        assert!(Updates::control(&view, claude, cx).is_some());
        assert!(Updates::control(&view, codex, cx).is_none());
    });
}

#[gpui::test]
fn a_notice_dismissed_while_updating_returns_with_the_result(cx: &mut TestAppContext) {
    let (view, _runtime) = setup(cx);
    let claude = HarnessId::new("claude");
    view.update(cx, |view, cx| {
        view.updates = vec![update("claude")];
        view.rows.insert(claude, RowState::Updating);
        view.dismiss(cx);
        assert!(!view.visible());
        assert!(matches!(view.rows.get(&claude), Some(RowState::Updating)));
        view.completed(claude, Err(CommandError::Protocol("synthetic".into())), cx);
        assert!(view.visible());
        assert!(matches!(view.rows.get(&claude), Some(RowState::Failed(_))));
    });
}
