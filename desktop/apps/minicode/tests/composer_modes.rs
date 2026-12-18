#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, px,
};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_native::composer::{
    Composer, ComposerEvent, DRAFT_PILL, DRAFT_ROW, OBJECTIVE_ERROR, OBJECTIVE_ROW,
    OBJECTIVES_PILL, SAVE_DRAFT, SEND,
};
use minicode_native::machine::Machine;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use serde_json::Value;

const MINICODE: &str = "/Users/demo/code/minicode";
const EDITOR: &str = "objective-editor-modal";

struct Host {
    composer: Entity<Composer>,
    events: Vec<ComposerEvent>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(div().w(px(560.)).child(self.composer.clone()))
    }
}

struct Rig<'a> {
    host: Entity<Host>,
    cx: &'a mut VisualTestContext,
    sent: Arc<support::flow::Sent>,
    _served: (support::MockServer, tokio::runtime::Runtime),
}

impl Rig<'_> {
    fn frames(&self, method: &str) -> Vec<Value> {
        self.sent
            .frames
            .lock()
            .expect("sent frames")
            .iter()
            .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
            .filter(|frame| frame["method"] == method)
            .collect()
    }

    fn composer(&self) -> Entity<Composer> {
        self.host
            .read_with(self.cx, |host, _| host.composer.clone())
    }

    fn text(&mut self) -> String {
        let composer = self.composer();
        composer.read_with(self.cx, |composer, cx| {
            composer
                .draft(cx)
                .map(|draft| draft.text)
                .unwrap_or_default()
        })
    }

    fn sent_texts(&self) -> Vec<String> {
        self.host.read_with(self.cx, |host, _| {
            host.events
                .iter()
                .filter_map(|event| match event {
                    ComposerEvent::Send { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    fn drawn(&mut self, selector: &'static str) -> bool {
        self.cx.update(|window, _| window.refresh());
        self.cx.run_until_parked();
        self.cx.debug_bounds(selector).is_some()
    }

    fn until(&mut self, label: &str, mut probe: impl FnMut(&mut Self) -> bool) {
        let started = Instant::now();
        while !probe(self) {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "{label} did not happen"
            );
            std::thread::sleep(Duration::from_millis(10));
            self.cx.run_until_parked();
        }
    }

    fn press(&mut self, selector: &'static str) {
        assert!(self.drawn(selector), "{selector} is not drawn");
        let bounds = self.cx.debug_bounds(selector).expect("drawn");
        self.cx
            .simulate_click(bounds.center(), gpui::Modifiers::none());
        self.cx.run_until_parked();
    }

    fn press_button(&mut self, id: &'static str) {
        self.cx.update(|window, cx| {
            minicode_ui::locator::start_locating(cx);
            minicode_ui::locator::begin_frame(cx);
            window.refresh();
        });
        self.cx.run_until_parked();
        self.cx.update(|window, cx| {
            let located = minicode_ui::locator::located(cx).to_vec();
            let button = minicode_ui::locator::find(
                &located,
                &minicode_ui::locator::Find::Id(id.into()),
                None,
            )
            .unwrap_or_else(|| panic!("{id} is not drawn"))
            .clone();
            minicode_ui::locator::press(&button, window, cx);
        });
        self.cx.run_until_parked();
    }

    fn send(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.cx.simulate_keystrokes("escape enter");
    }
}

fn session(id: &str, objectives: usize) -> HostSession {
    let objectives: Vec<Value> = (0..objectives)
        .map(|index| {
            serde_json::json!({
                "id": format!("obj-{index}"), "text": format!("goal {index}"),
                "createdAt": 0, "updatedAt": 0
            })
        })
        .collect();
    serde_json::from_value(serde_json::json!({
        "projectId": "project-minicode", "app": "minicode", "revision": 1, "status": "idle",
        "createdAt": 0, "updatedAt": 0, "objectives": objectives,
        "session": {
            "id": id, "harness": "claude", "model": "", "modelSettings": {},
            "runtimeMode": "supervised", "title": "S", "cwd": MINICODE, "blocks": []
        }
    }))
    .expect("a session in the demo project")
}

fn mount(
    cx: &mut TestAppContext,
    follow: impl FnOnce(&mut Composer, &mut Context<Composer>),
) -> Option<Rig<'_>> {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let (options, sent) = support::flow::observed(support::options());
    let machine = cx.update(|cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
        Machine::local(machines, source, cx)
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let composer = cx.new(|cx| Composer::new(None, false, machine, cx));
        cx.subscribe(&composer, |host: &mut Host, _, event, _| {
            host.events.push(event.clone())
        })
        .detach();
        Host {
            composer,
            events: Vec::new(),
        }
    });
    host.update_in(cx, |host, window, cx| {
        host.composer.update(cx, follow);
        window.focus(&host.composer.focus_handle(cx), cx);
    });
    let mut rig = Rig {
        host,
        cx,
        sent,
        _served: (server, runtime),
    };
    rig.until("the composer can send and its menus are loaded", |rig| {
        let composer = rig.composer();
        composer.read_with(rig.cx, |composer, cx| {
            !composer.models_pending(cx) && composer.menus().read(cx).files_listed()
        })
    });
    Some(rig)
}

fn followed(
    id: &'static str,
    objectives: usize,
) -> impl FnOnce(&mut Composer, &mut Context<Composer>) {
    move |composer, cx| composer.follow_session(&session(id, objectives), cx)
}

fn drafted(composer: &mut Composer, cx: &mut Context<Composer>) {
    composer.follow_draft(
        Some("project-minicode".to_owned()),
        MINICODE.to_owned(),
        "claude".to_owned(),
        cx,
    );
}

#[gpui::test]
fn objective_with_text_adds_it_normalized_to_the_session_and_sends_nothing(
    cx: &mut TestAppContext,
) {
    let Some(mut rig) = mount(cx, followed("session-2", 0)) else {
        return;
    };
    let composer = rig.composer();
    composer.update(rig.cx, |composer, cx| {
        composer.type_and_send("/objective   Ship the rail\r\nthen test  ", false, cx)
    });
    rig.until("the objective is added", |rig| {
        !rig.frames("sessions.addObjective").is_empty()
    });
    let added = &rig.frames("sessions.addObjective")[0]["params"];
    assert_eq!(added["sessionId"], "session-2");
    assert_eq!(added["text"], "Ship the rail\nthen test");
    rig.until("the prompt clears once the machine took it", |rig| {
        rig.text().is_empty()
    });
    assert!(rig.sent_texts().is_empty(), "nothing goes to the agent");
    assert!(
        !rig.drawn(OBJECTIVES_PILL),
        "a session shows no objective count"
    );
}

#[gpui::test]
fn an_objective_past_the_cap_names_the_limit_and_keeps_the_prompt_until_it_changes(
    cx: &mut TestAppContext,
) {
    let Some(mut rig) = mount(cx, followed("session-2", 20)) else {
        return;
    };
    rig.send("/objective one more");
    assert!(rig.drawn(OBJECTIVE_ERROR), "the cap is named");
    let shown = rig.composer().read_with(rig.cx, |composer, cx| {
        composer.objective_error(cx).map(str::to_owned)
    });
    assert_eq!(shown.as_deref(), Some("objectives_count=20, asked for 21"));
    assert_eq!(rig.text(), "/objective one more", "the prompt stays");
    assert!(rig.frames("sessions.addObjective").is_empty());
    rig.cx.simulate_input("!");
    assert!(!rig.drawn(OBJECTIVE_ERROR), "editing the prompt clears it");
}

#[gpui::test]
fn a_refused_objective_shows_the_machine_s_reason_under_the_prompt(cx: &mut TestAppContext) {
    let Some(mut rig) = mount(cx, followed("session-unknown", 0)) else {
        return;
    };
    rig.send("/objective keep it short");
    rig.until("the refusal shows", |rig| rig.drawn(OBJECTIVE_ERROR));
    assert_eq!(rig.text(), "/objective keep it short");
    assert!(rig.sent_texts().is_empty());
}

#[gpui::test]
fn objective_alone_clears_the_prompt_and_its_editor_saves_to_the_session(cx: &mut TestAppContext) {
    let Some(mut rig) = mount(cx, followed("session-2", 0)) else {
        return;
    };
    rig.send("/objective");
    assert!(rig.drawn(EDITOR), "the editor opens");
    assert_eq!(rig.text(), "", "the command leaves the prompt");
    rig.cx.simulate_input("Ask before deleting");
    rig.press_button("objective-editor-save");
    rig.until("the objective is added", |rig| {
        !rig.frames("sessions.addObjective").is_empty()
    });
    assert_eq!(
        rig.frames("sessions.addObjective")[0]["params"]["text"],
        "Ask before deleting"
    );
    rig.until("the editor closes", |rig| !rig.drawn(EDITOR));
    assert!(rig.sent_texts().is_empty());
}

#[gpui::test]
fn the_plus_row_opens_the_editor_and_cancel_returns_to_the_prompt(cx: &mut TestAppContext) {
    let Some(mut rig) = mount(cx, followed("session-2", 0)) else {
        return;
    };
    rig.press("composer-plus");
    rig.press(OBJECTIVE_ROW);
    assert!(rig.drawn(EDITOR));
    rig.press_button("objective-editor-cancel");
    assert!(!rig.drawn(EDITOR));
    rig.cx.simulate_input("hello");
    assert_eq!(rig.text(), "hello", "focus is back in the prompt");
    assert!(rig.frames("sessions.addObjective").is_empty());
}

#[gpui::test]
fn a_new_chat_keeps_its_objectives_counts_them_in_a_pill_and_the_pill_clears_them(
    cx: &mut TestAppContext,
) {
    let Some(mut rig) = mount(cx, drafted) else {
        return;
    };
    rig.send("/objective first");
    rig.send("/objective second");
    assert_eq!(rig.text(), "");
    let kept = rig
        .composer()
        .read_with(rig.cx, |composer, _| composer.new_chat_objectives());
    assert_eq!(kept, Some(vec!["first".to_owned(), "second".to_owned()]));
    assert!(rig.drawn(OBJECTIVES_PILL));
    assert!(
        rig.frames("sessions.addObjective").is_empty(),
        "a chat not created yet keeps them until its create"
    );
    rig.press(OBJECTIVES_PILL);
    assert!(!rig.drawn(OBJECTIVES_PILL));
    let kept = rig
        .composer()
        .read_with(rig.cx, |composer, _| composer.new_chat_objectives());
    assert_eq!(kept, None);
}

#[gpui::test]
fn an_ask_session_offers_no_objectives_and_its_command_stays_a_message(cx: &mut TestAppContext) {
    let mut ask = session("session-2", 0);
    ask.session.inbox_ask = Some(
        serde_json::from_value(serde_json::json!({
            "key": "github:pr:1", "title": "Fix the rail", "url": "https://example.com/pr/1",
            "provider": "github"
        }))
        .expect("an inbox ask"),
    );
    let Some(mut rig) = mount(cx, move |composer, cx| composer.follow_session(&ask, cx)) else {
        return;
    };
    rig.press("composer-plus");
    assert!(!rig.drawn(OBJECTIVE_ROW));
    rig.cx.simulate_keystrokes("escape");
    rig.send("/objective x");
    assert_eq!(rig.sent_texts(), ["/objective x"]);
}

#[gpui::test]
fn picking_objective_from_the_slash_list_drops_the_token_and_opens_the_editor(
    cx: &mut TestAppContext,
) {
    let Some(mut rig) = mount(cx, followed("session-2", 0)) else {
        return;
    };
    rig.cx.simulate_input("fix /objecti");
    rig.cx.simulate_keystrokes("tab");
    assert!(rig.drawn(EDITOR), "the pick opens the editor");
    assert_eq!(rig.text(), "fix ", "the token leaves the prompt");
    assert!(rig.sent_texts().is_empty());
}

fn draft_active(rig: &mut Rig<'_>) -> bool {
    let composer = rig.composer();
    composer.read_with(rig.cx, |composer, cx| composer.draft_active(cx))
}

fn send_label(rig: &mut Rig<'_>) -> &'static str {
    let composer = rig.composer();
    composer.read_with(rig.cx, |composer, cx| composer.send_label(cx))
}

#[gpui::test]
fn draft_mode_from_the_plus_menu_saves_the_message_as_the_session_s_draft_then_turns_off(
    cx: &mut TestAppContext,
) {
    let Some(mut rig) = mount(cx, followed("session-2", 0)) else {
        return;
    };
    assert_eq!(send_label(&mut rig), SEND);
    rig.press("composer-plus");
    rig.press(DRAFT_ROW);
    assert!(draft_active(&mut rig));
    assert!(rig.drawn(DRAFT_PILL));
    assert_eq!(send_label(&mut rig), SAVE_DRAFT);
    rig.cx.simulate_input("Keep this for later");
    rig.cx.simulate_keystrokes("enter");
    rig.until("the draft is saved", |rig| {
        !rig.frames("sessions.draft").is_empty()
    });
    assert_eq!(
        rig.frames("sessions.draft")[0]["params"]["text"],
        "Keep this for later"
    );
    rig.until("the prompt clears", |rig| rig.text().is_empty());
    assert!(rig.sent_texts().is_empty(), "the agent does not start");
    assert!(!draft_active(&mut rig), "the mode turns off once saved");
    assert!(!rig.drawn(DRAFT_PILL));
}

#[gpui::test]
fn a_leading_draft_command_shows_the_pill_and_the_pill_drops_the_command(cx: &mut TestAppContext) {
    let Some(mut rig) = mount(cx, followed("session-2", 0)) else {
        return;
    };
    rig.cx.simulate_input("/draft keep it");
    rig.cx.simulate_keystrokes("escape");
    assert!(rig.drawn(DRAFT_PILL), "the typed command is the same mode");
    rig.press(DRAFT_PILL);
    assert_eq!(rig.text(), "keep it");
    assert!(!rig.drawn(DRAFT_PILL));
    rig.cx.simulate_keystrokes("enter");
    assert_eq!(rig.sent_texts(), ["keep it"], "it sends as a message again");
    assert!(rig.frames("sessions.draft").is_empty());
}

#[gpui::test]
fn a_running_session_offers_no_draft_mode(cx: &mut TestAppContext) {
    let mut running = session("session-2", 0);
    running.status = minicode_connection::minicode_protocol::sessions::SessionStatus::Running;
    let Some(mut rig) = mount(cx, move |composer, cx| {
        composer.follow_session(&running, cx)
    }) else {
        return;
    };
    rig.press("composer-plus");
    assert!(rig.drawn(OBJECTIVE_ROW));
    assert!(!rig.drawn(DRAFT_ROW));
}
