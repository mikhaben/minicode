use gpui::{AppContext, Context};
use minicode_connection::machines::{MachineId, Machines};
use minicode_launch::{MockEndpoint, Screenshot};

use super::MiniApp;
use crate::live::Live;

const TWO_MACHINE_FAMILIES: [&str; 4] = [
    "minibot-agent-status-",
    "minibot-agent-report-",
    "minibot-subagents",
    "minibot-card-",
];

pub struct FixtureMachineNames;

impl gpui::Global for FixtureMachineNames {}

pub fn fixture_machine_name(id: &MachineId) -> Option<&'static str> {
    match id.0.as_str() {
        "atlas" => Some("Atlas"),
        "boreal" => Some("Boreal"),
        _ => None,
    }
}

pub(super) fn fixture_peers() -> Vec<minicode_connection::peers::Peer> {
    ["atlas", "boreal"]
        .map(|id| minicode_connection::peers::Peer {
            device_id: format!("synthetic-{id}"),
            environment_id: id.into(),
            name: fixture_machine_name(&MachineId(id.into()))
                .expect("fixture machine")
                .into(),
            base_url: format!("https://{id}.test"),
            state: "paired".into(),
        })
        .to_vec()
}

pub(super) fn applies(shot: Option<&Screenshot>) -> bool {
    shot.is_some_and(|shot| {
        let state = shot.state.trim_end_matches("-light");
        TWO_MACHINE_FAMILIES
            .iter()
            .any(|family| state.starts_with(family))
            || state.starts_with("minibot-settings-")
            || state.starts_with("minibot-accounts")
            || matches!(
                state,
                "minibot-home"
                    | "minibot-empty"
                    | "minibot-new-side-chat"
                    | "minibot-onboarding-agent"
                    | "minibot-onboarding-name"
                    | "minibot-search"
                    | "minibot-settings-appearance"
                    | "minibot-long-reply"
                    | "minibot-streaming"
                    | "minibot-approval"
                    | "minibot-background"
                    | "minibot-open-child"
                    | "minibot-uncertain"
                    | "minibot-queued"
                    | "minibot-turn-error"
            )
    })
}

pub(super) fn connect(
    endpoint: &MockEndpoint,
    runtime: &tokio::runtime::Handle,
    cx: &mut Context<Live>,
) -> Live {
    let machines = cx.new(|cx| {
        let mut machines = Machines::new(runtime.clone(), crate::live::options(None));
        #[cfg(test)]
        super::journey_app::hold_backoff(&mut machines, cx);
        for id in ["atlas", "boreal"] {
            machines.connect_url(
                MachineId(id.into()),
                endpoint.url.clone(),
                format!("{}-{id}", endpoint.ticket),
                cx,
            );
        }
        machines
    });
    Live::on_machine(machines, MachineId("atlas".into()), cx)
}

pub(crate) fn connect_this_mac(live: &Live, endpoint: &MockEndpoint, cx: &mut gpui::App) {
    if let Some((machines, _)) = live.settings_connection() {
        machines.update(cx, |machines, cx| {
            machines.connect_url(
                MachineId::local(),
                endpoint.url.clone(),
                endpoint.ticket.clone(),
                cx,
            );
        });
    }
}

impl MiniApp {
    pub(super) fn capture_machine_rows(
        &self,
        mut rows: Vec<minibot_native::machine_choice::MachineRow>,
    ) -> Vec<minibot_native::machine_choice::MachineRow> {
        if self.home_fixture {
            for row in &mut rows {
                if let Some(name) = fixture_machine_name(&row.id) {
                    row.name = name.into();
                }
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use minicode_launch::{Launch, MockEndpoint, Screenshot};

    use super::super::MiniApp;

    #[test]
    fn settings_captures_use_the_browser_sources_paired_machine_world() {
        for state in [
            "minibot-settings-mini",
            "minibot-settings-machines",
            "minibot-accounts",
        ] {
            let shot = Screenshot {
                state: state.into(),
                out: std::path::PathBuf::from("unused.png"),
                actions: Vec::new(),
            };
            assert!(
                super::applies(Some(&shot)),
                "{state} must not fall back to the single local demo machine"
            );
        }
    }

    fn wait<T: 'static>(
        cx: &mut VisualTestContext,
        entity: &Entity<T>,
        ready: impl Fn(&T) -> bool,
    ) {
        let mut changed = cx.notifications(entity);
        cx.foreground_executor().clone().block_test(async {
            loop {
                if entity.read_with(cx, |value, _| ready(value)) {
                    return;
                }
                changed.next().await.expect("the fixture remains mounted");
            }
        });
    }

    #[gpui::test]
    fn settings_covers_onboarding_actions_and_blocks_mouse_input_to_them(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let server = crate::support::serve_minibot("accounts");
        let root = tempfile::tempdir().expect("isolated onboarding fixture");
        let launch = Launch {
            data_root: root.path().to_owned(),
            mock: Some(MockEndpoint {
                url: server.url.clone(),
                ticket: server.ticket.clone(),
            }),
            platform_state: None,
            screenshot: Some(Screenshot {
                state: "minibot-home".into(),
                out: root.path().join("unused.png"),
                actions: Vec::new(),
            }),
            drive: None,
            launch_probe: None,
        };
        let (platform, theme) = crate::capture::launch_state(&launch).expect("capture platform");
        let runtime = minicode_connection::runtime().expect("runtime");
        cx.update(minicode_ui::field::bind_keys);
        let (app, cx) = cx.add_window_view(|window, cx| {
            let mut app = MiniApp::new(
                launch,
                None,
                theme,
                platform,
                runtime,
                super::super::notify_host::Effects::silent(),
                window,
                cx,
            );
            app.when_staged(|_, _| {});
            app
        });
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
        let live = app.read_with(cx, |app, _| app.live.clone());
        wait(cx, &live, |live| live.profile.is_some());
        let started = std::time::Instant::now();
        let next = loop {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            if let Some(next) = cx.debug_bounds("onboarding-next") {
                break next;
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(20));
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        app.update(cx, |app, cx| {
            app.open_settings(minibot_native::settings::Page::Appearance, cx)
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let content = cx
            .debug_bounds("settings-content")
            .expect("settings content");
        let covered = cx.debug_bounds("onboarding-next");
        assert!(
            covered.is_none(),
            "Settings must not paint onboarding actions, including a sticky Next: {covered:?}, {content:?}"
        );
        cx.simulate_click(next.center(), gpui::Modifiers::none());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("onboarding-back").is_none(),
            "modal mouse input cannot advance onboarding"
        );
        let next = cx
            .debug_bounds("onboarding-next")
            .expect("Next returns when Settings closes");
        cx.simulate_click(next.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("onboarding-back").is_some(),
            "Next remains usable outside Settings"
        );
    }

    #[gpui::test]
    fn the_native_home_fixture_has_both_browser_machines_and_the_full_side_chat_index(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let server = crate::support::serve_minibot("home");
        let root = tempfile::tempdir().expect("isolated home fixture");
        let launch = Launch {
            data_root: root.path().to_owned(),
            mock: Some(MockEndpoint {
                url: server.url.clone(),
                ticket: server.ticket.clone(),
            }),
            platform_state: None,
            screenshot: Some(Screenshot {
                state: "minibot-home".into(),
                out: root.path().join("unused.png"),
                actions: minicode_launch::parity_state("minibot-home")
                    .expect("home state")
                    .actions,
            }),
            drive: None,
            launch_probe: None,
        };
        let (platform, theme) =
            crate::capture::launch_state(&launch).expect("home capture platform");
        let runtime = minicode_connection::runtime().expect("runtime");
        cx.update(minicode_ui::field::bind_keys);
        let (app, cx) = cx.add_window_view(|window, cx| {
            let mut app = MiniApp::new(
                launch,
                None,
                theme,
                platform,
                runtime,
                super::super::notify_host::Effects::silent(),
                window,
                cx,
            );
            app.when_staged(|_, _| {});
            app
        });
        let live = app.read_with(cx, |app, _| app.live.clone());
        wait(cx, &live, |live| {
            live.home.is_some()
                || matches!(
                    live.status,
                    crate::live::Status::Reconnecting { .. } | crate::live::Status::Failed { .. }
                )
        });
        assert!(
            live.read_with(cx, |live, _| live.home.is_some()),
            "home connection: {:?}",
            live.read_with(cx, |live, _| live.status.clone())
        );
        let data = app.read_with(cx, |app, _| app.side_data.clone());
        wait(cx, &data, |data| data.loaded);
        app.read_with(cx, |app, cx| {
            let (machines, selected) = app.live.read(cx).machine().expect("chosen fixture machine");
            assert_eq!(
                machines.read(cx).machines().count(),
                2,
                "the browser home source pairs Atlas and Boreal"
            );
            assert_eq!(selected.0, "atlas");
            assert_eq!(
                app.machine_entry(cx)
                    .map(|entry| entry.0.to_string())
                    .as_deref(),
                Some("Atlas")
            );
            assert!(
                app.side_data
                    .read(cx)
                    .rows
                    .iter()
                    .any(|row| row.id == "session-rich"),
                "the baseline includes conversations outside the home project"
            );
        });
    }
}
