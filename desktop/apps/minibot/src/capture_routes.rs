use gpui::{App, AppContext, Context, Window};
use minibot_native::settings::Page;

use super::MiniApp;

pub(super) fn source(
    shot: Option<&minicode_launch::Screenshot>,
    endpoint: Option<&minicode_launch::MockEndpoint>,
    runtime: &tokio::runtime::Handle,
    cx: &mut Context<crate::live::Live>,
) -> Option<crate::live::Live> {
    use minicode_connection::link::{
        ConnectInfoSource, ConnectRefusal, InfoError, InfoFuture, RefusalReason,
    };
    use minicode_connection::machines::{MachineId, Machines};
    let state = shot?.state.trim_end_matches("-light");
    if super::capture_home::applies(shot) {
        return endpoint.map(|endpoint| {
            let live = super::capture_home::connect(endpoint, runtime, cx);
            if state == "minibot-settings-machines" {
                super::capture_home::connect_this_mac(&live, endpoint, cx);
            }
            live
        });
    }
    if state == "minibot-no-machines" {
        return Some(crate::live::Live::new(None, runtime, cx));
    }
    let reason = match state {
        "minibot-local-failed-home" => RefusalReason::StartFailed,
        "minibot-machines-unpaired-home" => RefusalReason::Unpaired,
        _ => return None,
    };
    struct Refused(RefusalReason);
    impl ConnectInfoSource for Refused {
        fn connect_info(&self) -> InfoFuture {
            let reason = self.0;
            Box::pin(async move {
                Err(InfoError::Refused(ConnectRefusal {
                    reason,
                    message: format!("Synthetic {}", reason.as_str()),
                }))
            })
        }
    }
    let id = MachineId::local();
    let machines = cx.new(|cx| {
        let mut machines = Machines::new(runtime.clone(), crate::live::options(None));
        machines.connect(id.clone(), std::sync::Arc::new(Refused(reason)), cx);
        machines
    });
    Some(crate::live::Live::on_machine(machines, id, cx))
}

pub(super) type Staged = Box<dyn FnOnce(&mut Window, &mut App)>;

pub(super) fn reveals_prompt(state: &str) -> bool {
    matches!(
        state.trim_end_matches("-light"),
        "minibot-uncertain" | "minibot-uncertain-archive" | "minibot-streaming"
    )
}

impl MiniApp {
    #[cfg(test)]
    pub(crate) fn when_staged(&mut self, then: impl FnOnce(&mut Window, &mut App) + 'static) {
        self.staged = Some(Box::new(then));
    }

    pub(super) fn stage_capture_route(
        &mut self,
        state: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if reveals_prompt(state) {
            let conversation = self.conversation.clone();
            let revealed = std::rc::Rc::new(std::cell::Cell::new(false));
            let subscription = cx.observe(&self.live, move |_, live, cx| {
                if revealed.get() {
                    return;
                }
                let first = live.read(cx).home.as_ref().and_then(|home| {
                    home.session
                        .blocks
                        .iter()
                        .find_map(|block| match block.as_ref() {
                            minicode_connection::minicode_protocol::sessions::Block::User(user) => {
                                Some(user.id.clone())
                            }
                            _ => None,
                        })
                });
                if let Some(id) = first {
                    revealed.set(true);
                    let conversation = conversation.clone();
                    cx.defer(move |cx| {
                        conversation.update(cx, |conversation, cx| {
                            conversation.reveal_capture_prompt(&id, cx)
                        })
                    });
                }
            });
            cx.on_release(move |_, _| drop(subscription)).detach();
        }
        let plan = minicode_launch::parity_state(state).unwrap_or_else(|error| failed(&error));
        if state.trim_end_matches("-light") == "minibot-approval"
            && let Some(minicode_launch::Action::Click(minicode_ui::locator::Find::Label(prefix))) =
                plan.actions.first()
            && !self.reveal_capture_rail(prefix, cx)
        {
            let prefix = prefix.clone();
            let revealed = std::rc::Rc::new(std::cell::Cell::new(false));
            let subscription = cx.observe(&self.side_data, move |app, _, cx| {
                if !revealed.get() && app.reveal_capture_rail(&prefix, cx) {
                    revealed.set(true);
                }
            });
            cx.on_release(move |_, _| drop(subscription)).detach();
        }
        let Some(open) = plan
            .url
            .split(['?', '&'])
            .find_map(|part| part.strip_prefix("open="))
        else {
            return;
        };
        if let Some(kind) = crate::capture::capture_plan(state)
            .unwrap_or_else(|error| failed(&error))
            .opened
        {
            self.show_side(crate::side_column::SideView::Card(kind), cx);
        } else if let Some(page) = open.strip_prefix("settings:") {
            let page = Page::GROUPS
                .iter()
                .flat_map(|group| group.iter())
                .find(|candidate| candidate.title().eq_ignore_ascii_case(page))
                .copied()
                .unwrap_or_else(|| failed(&format!("no native settings capture route for {open}")));
            self.open_settings(page, cx);
            self.settings
                .update(cx, |settings, cx| settings.capture_preview(cx));
        } else if let Some(session) = open
            .strip_prefix("session:")
            .and_then(|target| target.split_once(':').map(|(_, session)| session))
        {
            self.open_session(session.to_owned(), window, cx);
        } else {
            match open {
                "search" => self.open_search(window, cx),
                "new-task" => self
                    .new_chat
                    .update(cx, |dialog, cx| dialog.open(window, cx)),
                "subagents" => self.subagents.update(cx, |panel, cx| panel.show(cx)),
                _ => {}
            }
        }
    }

    fn reveal_capture_rail(&mut self, prefix: &str, cx: &mut Context<Self>) -> bool {
        let home = self.live.read(cx).home_id();
        let rows = crate::rail::rail_rows(self.side_data.read(cx).side_chats(home), |_| false);
        let Some(index) = rows.iter().position(|row| row.label().starts_with(prefix)) else {
            return false;
        };
        let home_search_new_and_divider = 4;
        let machine = usize::from(self.machine_entry(cx).is_some());
        self.rail_scroll
            .scroll_to_item(home_search_new_and_divider + machine + index);
        cx.notify();
        true
    }
}

fn failed(error: &str) -> ! {
    eprintln!("screenshot: {error}");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use minicode_ui::locator::{self, Find, Target};

    #[gpui::test]
    fn a_capture_can_press_a_real_conversation_below_the_rails_viewport(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated rail capture");
        cx.update(locator::start_locating);
        let (app, cx) = super::super::rail_host::tests::wide(cx, root.path());
        app.update(cx, |app, cx| {
            app.side_data.update(cx, |data, cx| {
                data.rows = (0..30).map(|index| serde_json::from_value(serde_json::json!({
                    "id": format!("chat-{index}"), "projectId": "synthetic", "revision": 1,
                    "status": "idle", "createdAt": index, "updatedAt": index,
                    "title": if index == 29 { "Polish the session sidebar".to_owned() } else { format!("Other chat {index}") },
                    "harness": "claude", "cwd": "/synthetic", "model": "", "runtimeMode": "supervised"
                })).expect("synthetic rail row")).collect();
                cx.notify();
            });
        });
        cx.run_until_parked();
        let target = Find::Label("Polish the session sidebar".into());
        assert!(cx.read(|cx| {
            locator::find(locator::located(cx), &target, Some(Target::Press)).is_none()
        }));
        app.update_in(cx, |app, window, cx| {
            app.stage_capture_route("minibot-approval", window, cx)
        });
        cx.run_until_parked();
        assert!(
            cx.read(
                |cx| locator::find(locator::located(cx), &target, Some(Target::Press)).is_some()
            ),
            "capture replay must reveal the real rail row before pressing it"
        );
    }

    #[gpui::test]
    fn replay_can_expand_and_collapse_the_real_rail(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated rail capture");
        cx.update(locator::start_locating);
        let (app, cx) = super::super::rail_host::tests::wide(cx, root.path());
        for label in ["Expand the rail", "Collapse the rail"] {
            let target = minicode_launch::testing::locate(
                cx,
                &Find::Label(label.into()),
                Some(Target::Press),
            )
            .expect(label);
            cx.update(|window, cx| locator::press(&target, window, cx));
            cx.run_until_parked();
        }
        assert_eq!(
            app.read_with(cx, |app, _| app.preferences.rail),
            minibot_native::rail_layout::RailState::Folded
        );
    }
}
