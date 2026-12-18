use std::time::Duration;

use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, deferred, div, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{MORPH, Orb, OrbState, TRACKS_STARTED, layer, layer_root};

struct Row {
    lifted: bool,
    state: OrbState,
    shown: bool,
}

impl Render for Row {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let orb = || {
            div()
                .size(px(24.))
                .child(Orb::new("row").state(self.state).size(px(24.)))
        };
        let row = self.shown.then(|| {
            if self.lifted {
                deferred(orb()).into_any_element()
            } else {
                orb().into_any_element()
            }
        });
        div()
            .size_full()
            .child(layer("orbs", layer_root(div().children(row))))
    }
}

fn tracks_started() -> u32 {
    gpui::frame_stats::take()
        .counters
        .into_iter()
        .find_map(|(name, count)| (name == TRACKS_STARTED).then_some(count))
        .unwrap_or(0)
}

#[gpui::test]
fn an_orb_keeps_its_track_while_its_row_is_lifted_and_set_down(cx: &mut TestAppContext) {
    gpui::frame_stats::enable();
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (view, cx) = cx.add_window_view(|_, _| Row {
        lifted: false,
        state: OrbState::Working,
        shown: true,
    });
    cx.run_until_parked();
    assert_eq!(tracks_started(), 1, "the first draw starts the track");
    for (lifted, state) in [
        (true, OrbState::Done),
        (true, OrbState::Working),
        (false, OrbState::Done),
        (true, OrbState::Idle),
    ] {
        view.update(cx, |row, cx| {
            row.lifted = lifted;
            row.state = state;
            cx.notify();
        });
        cx.run_until_parked();
        cx.executor()
            .advance_clock(Duration::from_secs_f64(MORPH / 2.));
        cx.run_until_parked();
        assert_eq!(
            tracks_started(),
            0,
            "lifted {lifted}: the change to {state:?} morphs on from what was drawn"
        );
    }
    for shown in [false, true] {
        view.update(cx, |row, cx| {
            row.shown = shown;
            cx.notify();
        });
        cx.run_until_parked();
    }
    assert_eq!(
        tracks_started(),
        1,
        "an orb that left the screen starts over when it returns"
    );
}
