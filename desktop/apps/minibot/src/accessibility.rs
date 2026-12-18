use std::cell::Cell;
use std::rc::Rc;

use gpui::TestAppContext;
use minicode_launch::accessibility::{Report, inventoried, known_gaps, report, stage};
use minicode_launch::{Launch, MockEndpoint, Screenshot};

use crate::app::{MiniApp, register_fonts};
use crate::capture::launch_state;
use crate::support;

type Kept = (support::MockServer, tempfile::TempDir);

fn staged(state: &str, cx: &mut TestAppContext) -> Option<Report> {
    let (cx, _kept) = staged_window(state, cx)?;
    Some(report(state, cx))
}

pub(crate) fn staged_window<'a>(
    state: &str,
    cx: &'a mut TestAppContext,
) -> Option<(&'a mut gpui::VisualTestContext, Kept)> {
    cx.executor().allow_parking();
    let server = support::serve_state(state);
    let data = tempfile::tempdir().expect("an isolated data root");
    let actions = minicode_launch::parity_state(state)
        .expect("an inventoried state is in states.json")
        .actions;
    let launch = Launch {
        data_root: data.path().to_owned(),
        mock: Some(MockEndpoint {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        }),
        platform_state: None,
        screenshot: Some(Screenshot {
            state: state.to_owned(),
            out: data.path().join("never-written.png"),
            actions,
        }),
        drive: None,
        launch_probe: None,
    };
    let (platform, theme) = launch_state(&launch).expect("the state stages as --screenshot does");
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    cx.update(|cx| {
        register_fonts(cx).expect("the bundled fonts");
        minicode_ui::field::bind_keys(cx);
    });
    let staged = Rc::new(Cell::new(false));
    let done = staged.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let mut app = MiniApp::new(
            launch,
            None,
            theme,
            platform,
            runtime,
            crate::app::notify_host::Effects::silent(),
            window,
            cx,
        );
        app.when_staged(move |_, _| done.set(true));
        app
    });
    stage(cx, &staged, state);
    Some((cx, (server, data)))
}

fn offers_jump(cx: &mut gpui::VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    minicode_launch::accessibility::tree(cx)
        .controls()
        .contains(&minicode_ui::a11y::Control {
            role: "Button".into(),
            name: "Jump to latest".into(),
        })
}

#[gpui::test]
fn a_feed_opened_on_its_reply_offers_jump_to_latest_until_it_reaches_the_end_and_once_scrolled_up(
    cx: &mut TestAppContext,
) {
    let Some((cx, _kept)) = staged_window("minibot-long-reply", cx) else {
        return;
    };
    cx.simulate_a11y_activation();
    assert!(
        offers_jump(cx),
        "the feed opens on the long reply, whose end is below the view"
    );
    let jump = cx
        .debug_bounds("jump-to-end")
        .expect("Jump to latest is drawn");
    cx.simulate_click(jump.center(), gpui::Modifiers::none());
    assert!(!offers_jump(cx), "at the end there is nothing to jump to");
    let over_feed = gpui::point(gpui::px(720.), gpui::px(400.));
    cx.simulate_mouse_move(over_feed, None, gpui::Modifiers::none());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: over_feed,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(600.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    assert!(offers_jump(cx), "reading back up offers it again");
}

macro_rules! states {
    ($($test:ident => $id:literal),* $(,)?) => {
        $(
            mod $test {
                use super::*;

                #[gpui::test]
                #[ignore = concat!("a11y gap: ", $id, ", see desktop/parity/a11y/known-gaps.json")]
                fn matches_react(cx: &mut TestAppContext) {
                    if let Some(report) = staged($id, cx) {
                        let problems = report.problems();
                        assert!(problems.is_empty(), "{}", problems.join("\n"));
                    }
                }

                #[gpui::test]
                fn misses_only_its_known_gaps(cx: &mut TestAppContext) {
                    if let Some(report) = staged($id, cx) {
                        let problems = report.unknown_gaps(&known_gaps($id));
                        assert!(problems.is_empty(), "{}", problems.join("\n"));
                    }
                }
            }
        )*

        #[test]
        fn every_inventoried_minibot_state_has_a_test() {
            let mut listed = vec![$($id.to_owned()),*];
            listed.sort();
            assert_eq!(listed, inventoried("minibot"));
        }
    };
}

states! {
    home => "minibot-home",
    new_side_chat => "minibot-new-side-chat",
    onboarding_name => "minibot-onboarding-name",
    search => "minibot-search",
    settings_appearance => "minibot-settings-appearance",
}
