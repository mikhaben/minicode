use std::path::PathBuf;

use gpui::{
    AnyView, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowAppearance, div, prelude::*, px,
};
use minibot_native::settings::DefaultModel;
use minibot_native::settings::engine::Engine;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::AgentModel;
use minicode_launch::headless::Capture;
use minicode_minibot_logic::rules::agent_options::AgentOptions;
use minicode_theme::MiniMode;
use serde_json::json;

use crate::archive_dialog::ArchiveDialog;
use crate::live::{Live, Status};
use crate::mascot::MiniAssets;
use crate::model_pill::ModelPill;
use crate::session_agent::SessionAgent;
use crate::session_agent::tests::options;

const SHOT_PAD: f32 = 32.;
const ENGINE_WIDTH: f32 = 640.;

#[test]
#[ignore = "off-screen MiniBot model availability; set VISUALS_CAPTURE_OUT"]
fn capture_minibot_model_availability() {
    use minibot_native::onboarding::{HomeOpen, Onboarding};
    use minicode_app_client::rules::{catalog::HARNESSES, models::ModelCatalogState};
    use minicode_connection::minicode_protocol::sessions::HostModelCatalog;
    use minicode_connection::{
        machines::{MachineId, Machines},
        model_catalogs::ModelCatalogs,
    };
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("isolated output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    for (mode, name, appearance) in [
        (MiniMode::Night, "night", WindowAppearance::Dark),
        (MiniMode::Day, "day", WindowAppearance::Light),
    ] {
        for shot in [
            "side-zero",
            "side-substitute",
            "onboarding-empty",
            "bound-sign-in",
            "bound-retry",
        ] {
            let mut capture = Capture::new(MiniAssets);
            capture.app().update(|cx| {
                crate::app::register_fonts(cx).expect("bundled fonts");
                crate::app::apply_theme(mode, cx);
            });
            let handle = runtime.handle().clone();
            capture.open(appearance, move |window, cx| {
                use minicode_connection::minicode_protocol::settings::Settings;
                let id = MachineId::local();
                let machines = cx.new(|_| Machines::new(handle, crate::live::options(None)));
                let models = if shot == "side-substitute" { json!({"codex":[{"id":"codex:gpt-5.4","harness":"codex","name":"GPT-5.4"}]}) } else { json!({}) };
                let catalog: HostModelCatalog = serde_json::from_value(json!({
                    "models": models,"errors":{"claude":"The provider refused this request."}
                })).expect("synthetic catalog");
                let state = HARNESSES.into_iter().fold(ModelCatalogState::default(), |prior, harness| prior.read(harness, &catalog).expect("first answer"));
                ModelCatalogs::shared(cx).update(cx, |store, cx| store.set_state(&machines, &id, Some("p-home"), state, cx));
                let profile = serde_json::from_value(json!({
                    "name":"Mini","shape":"squircle","color":"mint","tone":"warm","keepInMind":"","onboarded":shot!="onboarding-empty","updatedAt":0,
                    "home":{"sessionId":"home-1","projectId":"p-home","cwd":"/synthetic"}
                })).expect("synthetic profile");
                if shot == "onboarding-empty" {
                    let open = cx.new(|_| HomeOpen::new("Synthetic", true));
                    open.update(cx, |open, cx| { open.settings(Settings::default(), cx); open.catalog(Ok(catalog), cx); });
                    return Host(cx.new(|cx| Onboarding::new(open, profile, cx)).into(), false);
                }
                let live = cx.new(|cx| Live::with_sink(Status::Open { generation:1, environment:"synthetic".into() },
                    Some(crate::live::Sink::Machines { machines, id }), cx));
                live.update(cx, |live, _| {
                    live.profile = Some(profile);
                    live.home = Some(serde_json::from_value(json!({
                        "app":"minibot","projectId":"p-home","revision":0,"status":"idle","createdAt":0,"updatedAt":0,
                        "session":{"id":"home-1","title":"Mini","cwd":"/synthetic","harness":"claude","model":"claude:opus-5-5","modelSettings":{},"runtimeMode":"supervised",
                            "blocks":[{"id":"notice","role":"system","notice":"error","text":"Provider refused.","authRequired":shot=="bound-sign-in"}]}
                    })).expect("synthetic session"));
                });
                if shot.starts_with("side") {
                    let dialog = cx.new(|cx| crate::new_side_chat::NewSideChat::new(live, cx));
                    dialog.update(cx, |dialog, cx| { dialog.open(window, cx); dialog.set_text("Keep the typed message".into(), cx); });
                    Host(dialog.into(), false)
                } else {
                    let drafts = cx.new(|_| crate::drafts::DraftStore::default());
                    Host(cx.new(|cx| crate::composer::Composer::new(live, drafts, window, cx)).into(), true)
                }
            });
            capture.settle(shot);
            capture.save_png(&out.join(format!("minibot-{shot}-{name}.png")));
        }
    }
}

struct Host(AnyView, bool);

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.global::<minicode_theme::MiniTokens>();
        div()
            .size_full()
            .bg(tokens.panel)
            .font_family(tokens.font_ui)
            .text_color(tokens.ink)
            .when(self.1, |host| {
                host.flex().flex_col().justify_end().p(px(SHOT_PAD))
            })
            .child(self.0.clone())
    }
}

fn live(cx: &mut Context<Host>) -> Entity<Live> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.profile = Some(
            serde_json::from_value(json!({
                "name": "Pip", "shape": "round", "color": "mint", "tone": "warm", "keepInMind": "",
                "onboarded": true, "updatedAt": 1,
                "home": { "sessionId": "home-1", "projectId": "p-home", "cwd": "/synthetic" }
            }))
            .expect("a synthetic profile"),
        );
        live.home = Some(
            serde_json::from_value(json!({
                "projectId": "p-home", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0,
                "status": "idle",
                "session": { "id": "home-1", "title": "Pip", "cwd": "/synthetic", "harness": "claude",
                    "model": "sonnet", "modelSettings": {}, "runtimeMode": "supervised", "blocks": [] }
            }))
            .expect("a synthetic home session"),
        );
    });
    live
}

fn switch(cx: &mut Context<Host>) -> AnyView {
    let live = live(cx);
    let agent = SessionAgent::shared(&live, cx);
    let menu = cx.new(|cx| ModelPill::new(live, cx));
    agent.update(cx, |agent, cx| {
        agent.ready(options(), cx);
        let codex = serde_json::from_value(json!({
            "id": "gpt", "name": "gpt", "harness": "codex", "settings": []
        }))
        .expect("a synthetic model");
        agent.pick(&codex, cx);
    });
    menu.into()
}

fn sonnet() -> AgentModel {
    serde_json::from_value(json!({
        "id": "sonnet", "name": "Claude Sonnet 5.5", "harness": "claude",
        "settings": [
            { "id": "effort", "label": "Effort", "kind": "select", "value": "high",
              "options": [{ "value": "low", "label": "Low" }, { "value": "medium", "label": "Medium" },
                          { "value": "high", "label": "High" }, { "value": "xhigh", "label": "Extra high" },
                          { "value": "max", "label": "Max" }] },
            { "id": "fast", "label": "Fast", "kind": "select", "value": "false",
              "options": [{ "value": "false", "label": "Off" }, { "value": "true", "label": "On" }] },
            { "id": "context", "label": "Context", "kind": "select", "value": "200k",
              "options": [{ "value": "200k", "label": "200K" }, { "value": "1m", "label": "1M" }] }
        ]
    }))
    .expect("a synthetic model")
}

fn ready() -> AgentOptions {
    let mut ready = options();
    if let Some(models) = ready.catalog.models.get_mut(&HarnessId::new("claude")) {
        models.retain(|model| model.id != "sonnet");
        models.push(sonnet());
    }
    ready
}

fn card(list: bool, window: &mut Window, cx: &mut Context<Host>) -> AnyView {
    let live = live(cx);
    let agent = SessionAgent::shared(&live, cx);
    let pill = cx.new(|cx| ModelPill::new(live, cx));
    agent.update(cx, |agent, cx| agent.ready(ready(), cx));
    let picker = pill.read(cx).picker().clone();
    cx.defer_in(window, move |_, window, cx| {
        picker.update(cx, |picker, cx| {
            picker.toggle(window, cx);
            if list {
                picker.open_browser(window, cx);
            }
        })
    });
    pill.into()
}

fn engine(cx: &mut Context<Host>) -> AnyView {
    let options = ready();
    let engine = cx.new(|cx| {
        let mut engine = Engine::new(cx);
        engine.name = "Pip".into();
        engine.machine_name = "Atlas".into();
        engine.catalog_loaded = true;
        engine.settings_loaded = true;
        engine.model = Some(sonnet());
        engine.pinned = Some(DefaultModel {
            harness: HarnessId::new("claude"),
            model: "sonnet".into(),
            model_settings: [("effort".to_owned(), "xhigh".to_owned())].into(),
        });
        engine.harnesses = options.harnesses.clone();
        engine.catalog = options.catalog.clone();
        engine
    });
    cx.new(|_| Narrow(engine.into())).into()
}

struct Narrow(AnyView);

impl Render for Narrow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(ENGINE_WIDTH))
            .p(px(SHOT_PAD))
            .child(self.0.clone())
    }
}

fn archive(window: &mut Window, cx: &mut Context<Host>) -> AnyView {
    let live = live(cx);
    let dialog = cx.new(|cx| ArchiveDialog::new(live, cx));
    dialog.update(cx, |dialog, cx| dialog.open(window, cx));
    dialog.into()
}

#[test]
#[ignore = "off-screen frames of MiniBot's model switch dialog, model card, model list, Settings > Engine and archive dialog in Night and Day; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_minibot_switch_and_archive_dialogs_in_night_and_day() {
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    for (mode, name, appearance) in [
        (MiniMode::Night, "night", WindowAppearance::Dark),
        (MiniMode::Day, "day", WindowAppearance::Light),
    ] {
        for shot in [
            "model-switch",
            "model-card",
            "model-list",
            "engine-default-model",
            "archive",
        ] {
            let mut capture = Capture::new(MiniAssets);
            capture.app().update(|cx| {
                crate::app::register_fonts(cx).expect("the bundled fonts");
                crate::app::apply_theme(mode, cx);
            });
            capture.open(appearance, move |window, cx| {
                let view = match shot {
                    "archive" => archive(window, cx),
                    "model-card" => card(false, window, cx),
                    "model-list" => card(true, window, cx),
                    "engine-default-model" => engine(cx),
                    _ => switch(cx),
                };
                Host(view, shot.starts_with("model-"))
            });
            capture.settle(shot);
            capture.save_png(&out.join(format!("{shot}-{name}.png")));
        }
    }
}
