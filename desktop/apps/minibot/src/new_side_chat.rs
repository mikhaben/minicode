use std::time::Instant;

use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, IntoElement,
    MouseButton, Render, SharedString, Stateful, Task, Window, div, prelude::*, px,
};
use minibot_native::settings::{DefaultModel, DefaultModels};
use minibot_native::side_chats::new_side_chat;
use minicode_app_client::rules::machine_status::machine_status_kind;
use minicode_app_client::rules::model_availability::{
    Decision, Input, Preference, new_model_selection, resolve_model_availability,
};
use minicode_app_client::rules::new_chat::HARNESS_ORDER;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::sessions::SessionsCreate;
use minicode_connection::minicode_protocol::settings::{
    LastUsedModel, ModelDefaults, SettingChange, SettingKey, SettingsGet, SettingsGetParams,
};
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_theme::MiniTokens;
use minicode_ui::focus;
use minicode_ui::modal::{self, Modal, Motion, Phase};
use minicode_ui::{
    Field, FieldEvent, FieldKind, Icon, InputLook, LucideIcon, TextInput, minibot_tokens,
};

use crate::app::card_ring;
use crate::live::{Live, Status};
use minibot_native::machine_choice::{MachineIdentity, named_machine};
use minibot_native::pressable::Pressable;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_13, PX_14, PX_15, PX_19, TextStep, TypeScaled};

pub const TITLE: &str = "New side chat";
pub const PROMPT: &str = "What should it do?";
pub const START: &str = "Start side chat";
pub const MAY_HAVE_STARTED: &str = "The side chat may have started. Retry to confirm.";
pub const CONNECT_FIRST: &str = "Connect a machine first.";

const WIDTH: f32 = 520.;
const LAYER_PAD: f32 = 24.;
const PAD: f32 = 16.;
const HEAD_BOTTOM: f32 = 8.;
const BODY_TOP: f32 = 4.;
const BODY_GAP: f32 = 12.;
const TITLE_SIZE: TextStep = PX_19;
const TITLE_LINE: f32 = 1.2;
const ROUND: f32 = 40.;
const ICON: f32 = 18.;
const INPUT_SIZE: TextStep = PX_15;
const INPUT_LINE: f32 = 1.45;
const INPUT_ROWS: f32 = 4.;
const NOTE_SIZE: TextStep = PX_13;
const NOTE_LINE: f32 = 1.5;
const ALERT_SIZE: TextStep = PX_14;
const ALERT_PAD: f32 = 12.;
const BUTTON_HEIGHT: f32 = 44.;
const BUTTON_ICON: f32 = 17.;
const BUTTON_SIZE: TextStep = PX_14;
const RETRY_HEIGHT: f32 = 36.;
const RETRY_SIZE: TextStep = PX_13;
const QUIET_RING: f32 = 1.5;
const QUIET_SHARE: f32 = 0.22;
const DISABLED: f32 = 0.6;

pub struct Started(pub String);

enum Outcome {
    Pending,
    Refused(String),
    Uncertain { command_id: String },
}

struct Shown {
    phase: Phase,
    since: Instant,
}

pub struct NewSideChat {
    live: Entity<Live>,
    field: Entity<Field>,
    shown: Option<Shown>,
    opener: Option<FocusHandle>,
    modal_focus: minicode_ui::modal::ModalFocus,
    outcome: Option<Outcome>,
    leave: Option<Task<()>>,
    machine: Option<Entity<MachineIdentity>>,
    last_used: LastUsedModel,
}

impl EventEmitter<Started> for NewSideChat {}

impl NewSideChat {
    pub fn new(live: Entity<Live>, cx: &mut Context<NewSideChat>) -> NewSideChat {
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_placeholder(PROMPT, cx);
            field.set_label(PROMPT);
            let rows = px(INPUT_SIZE.size() * INPUT_LINE * INPUT_ROWS);
            field.set_height_range(rows, rows, cx);
            field
        });
        cx.subscribe(&field, |dialog, _, event: &FieldEvent, cx| match event {
            FieldEvent::Submit | FieldEvent::SubmitSecondary => dialog.start(false, cx),
            FieldEvent::Changed => cx.notify(),
        })
        .detach();
        cx.observe(&live, |_, _, cx| cx.notify()).detach();
        let catalogs = ModelCatalogs::shared(cx);
        cx.observe(&catalogs, |_, _, cx| cx.notify()).detach();
        NewSideChat {
            live,
            field,
            shown: None,
            opener: None,
            modal_focus: minicode_ui::modal::ModalFocus::new(cx),
            outcome: None,
            leave: None,
            machine: None,
            last_used: LastUsedModel::default(),
        }
    }

    pub fn set_machine(
        &mut self,
        identity: Option<Entity<MachineIdentity>>,
        cx: &mut Context<NewSideChat>,
    ) {
        self.machine = identity;
        cx.notify();
    }

    #[cfg(test)]
    pub fn draft<'a>(&self, cx: &'a App) -> &'a str {
        self.field.read(cx).text()
    }

    pub fn text(&self, cx: &App) -> String {
        self.field.read(cx).text().to_owned()
    }

    pub fn set_text(&mut self, text: String, cx: &mut Context<NewSideChat>) {
        self.field.update(cx, |field, cx| field.set_text(text, cx));
    }

    pub fn is_open(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|shown| shown.phase == Phase::Entering)
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<NewSideChat>) {
        if self.is_open() {
            return;
        }
        self.leave = None;
        self.opener = window.focused(cx);
        self.shown = Some(Shown {
            phase: Phase::Entering,
            since: cx.background_executor().now(),
        });
        self.read_models(false, cx);
        self.last_used = LastUsedModel::default();
        if let Some((machines, id)) = self.live.read(cx).machine() {
            let request = machines.read(cx).request::<SettingsGet>(
                &id,
                SettingsGetParams {
                    keys: vec![SettingKey::ModelsLastUsed],
                },
                cx,
            );
            cx.spawn(async move |dialog, cx| {
                if let Ok(result) = request.await {
                    let _gone = dialog.update(cx, |dialog, cx| {
                        if dialog
                            .live
                            .read(cx)
                            .machine()
                            .is_some_and(|(_, current)| current == id)
                            && let Some(last) =
                                result.values.into_iter().find_map(|value| match value {
                                    SettingChange::ModelsLastUsed(last) => Some(last),
                                    _ => None,
                                })
                        {
                            dialog.last_used = last;
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<NewSideChat>) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if shown.phase == Phase::Leaving {
            return;
        }
        shown.phase = Phase::Leaving;
        shown.since = cx.background_executor().now();
        if let Some(opener) = self.opener.take() {
            window.focus(&opener, cx);
        }
        let leave = modal::transition(Motion::Fade, cx);
        self.leave = Some(cx.spawn(async move |dialog, cx| {
            cx.background_executor().timer(leave).await;
            let _gone = dialog.update(cx, |dialog, cx| {
                dialog.shown = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn cut_off(&self, cx: &App) -> Option<String> {
        match &self.live.read(cx).status {
            Status::Failed { message, .. } if !message.is_empty() => Some(message.clone()),
            status @ Status::Failed { .. } => status
                .link()
                .map(|link| machine_status_kind(&link, None).word().to_owned()),
            _ => None,
        }
    }

    fn startable(&self, cx: &App) -> bool {
        let live = self.live.read(cx);
        live.home.is_some()
            && live.machine().is_some()
            && self.cut_off(cx).is_none()
            && matches!(self.model_choice(cx), Some(Decision::Chosen { .. }))
            && !self.field.read(cx).text().trim().is_empty()
            && self.outcome.as_ref().is_none_or(|outcome| {
                !matches!(outcome, Outcome::Pending | Outcome::Uncertain { .. })
            })
    }

    fn read_models(&self, refresh: bool, cx: &mut App) {
        let live = self.live.read(cx);
        let (Some((machines, id)), Some(home)) = (live.machine(), &live.home) else {
            return;
        };
        let project = home.project_id.clone();
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.load(&machines, &id, Some(project), &HARNESS_ORDER, refresh, cx)
        });
    }

    fn model_catalog<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a minicode_app_client::rules::models::ModelCatalogState> {
        let live = self.live.read(cx);
        let home = live.home.as_ref()?;
        let (_, id) = live.machine()?;
        ModelCatalogs::read_shared(cx)?.state(&id, Some(&home.project_id))
    }

    fn model_choice(&self, cx: &App) -> Option<Decision> {
        let live = self.live.read(cx);
        let home = live.home.as_ref()?;
        let (_, id) = live.machine()?;
        let state = self.model_catalog(cx)?;
        let side = live
            .profile
            .as_ref()
            .and_then(|profile| profile.side_chat_agent.as_ref());
        let default = cx
            .try_global::<DefaultModels>()
            .and_then(|defaults| defaults.0.get(&id.0))
            .map(DefaultModel::agent);
        let params = new_side_chat(home, side, default.as_ref(), "");
        let preference = Preference {
            harness: params.harness,
            model: Some(params.model),
            model_settings: params.model_settings,
            runtime_mode: Some(params.runtime_mode),
        };
        let input = Input::from_state(
            state,
            new_model_selection(&ModelDefaults::default(), &self.last_used, &[preference]),
        );
        Some(resolve_model_availability(&input).selection)
    }

    pub fn start(&mut self, retry: bool, cx: &mut Context<NewSideChat>) {
        let task = if retry {
            let Some(Outcome::Uncertain { command_id }) = &self.outcome else {
                return;
            };
            let Some((machines, id)) = self.live.read(cx).machine() else {
                return;
            };
            machines
                .read(cx)
                .retry::<SessionsCreate>(&id, command_id.clone(), cx)
        } else {
            if !self.startable(cx) {
                return;
            }
            let live = self.live.read(cx);
            let (Some(home), Some((machines, id))) = (live.home.as_ref(), live.machine()) else {
                return;
            };
            let side_chat = live
                .profile
                .as_ref()
                .and_then(|profile| profile.side_chat_agent.as_ref());
            let default = cx
                .try_global::<DefaultModels>()
                .and_then(|defaults| defaults.0.get(&id.0))
                .map(DefaultModel::agent);
            let mut params = new_side_chat(
                home,
                side_chat,
                default.as_ref(),
                self.field.read(cx).text(),
            );
            let Some(Decision::Chosen { effective, .. }) = self.model_choice(cx) else {
                return;
            };
            params.harness = effective.harness;
            params.model = effective.model;
            params.model_settings = effective.model_settings;
            params.runtime_mode = effective.runtime_mode;
            machines.read(cx).request::<SessionsCreate>(&id, params, cx)
        };
        self.outcome = Some(Outcome::Pending);
        cx.spawn(async move |dialog, cx| {
            let result = task.await;
            let _gone = dialog.update(cx, |dialog, cx| {
                dialog.outcome = match result {
                    Ok(receipt) => {
                        dialog.field.update(cx, |field, cx| field.set_text("", cx));
                        cx.emit(Started(receipt.session_id));
                        None
                    }
                    Err(CommandError::Uncertain { command_id }) => {
                        Some(Outcome::Uncertain { command_id })
                    }
                    Err(error) => Some(Outcome::Refused(error.to_string())),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn unavailable(&self, cx: &App) -> Option<String> {
        let live = self.live.read(cx);
        if live.home.is_some() {
            return self.cut_off(cx);
        }
        let Some((machines, id)) = live.machine() else {
            return Some(CONNECT_FIRST.to_owned());
        };
        let machine = named_machine(&machines, &id, self.machine.as_ref(), cx);
        let name = live
            .profile
            .as_ref()
            .map_or("Mini", |profile| profile.name.as_str());
        Some(format!("Finish setting up {name} on {machine} first."))
    }

    fn sheet(&self, t: &MiniTokens, cx: &mut Context<NewSideChat>) -> Stateful<Div> {
        let startable = self.startable(cx);
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .pt(px(PAD))
            .px(px(PAD))
            .pb(px(HEAD_BOTTOM))
            .child(
                div()
                    .flex_1()
                    .font_family(t.font_display)
                    .font_weight(t.display_weight)
                    .text_step(TITLE_SIZE)
                    .line_height(px(TITLE_SIZE.size() * TITLE_LINE))
                    .letter_spacing(px(TITLE_SIZE.size() * t.display_track_em))
                    .child(TITLE),
            )
            .child(
                div()
                    .id("new-side-chat-close")
                    .debug_selector(|| "new-side-chat-close".to_owned())
                    .named(gpui::Role::Button, "Close new side chat")
                    .pressable(t)
                    .size(px(ROUND))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(t.sunk)
                    .cursor_pointer()
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.close(window, cx)))
                    .child(Icon::new(LucideIcon::X, px(ICON), t.ink)),
            );
        let mut quiet_ring = t.ask_ink;
        quiet_ring.a *= QUIET_SHARE;
        let alert = |text: SharedString| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(ALERT_PAD))
                .pl(px(PAD))
                .pr(px(ALERT_PAD))
                .rounded(t.r_lg)
                .bg(t.surface)
                .shadow(vec![card_ring(t)])
                .text_color(t.attn)
                .text_step(ALERT_SIZE)
                .child(div().flex_1().min_w_0().child(text))
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(BODY_GAP))
            .pt(px(BODY_TOP))
            .px(px(PAD))
            .pb(px(PAD))
            .children(self.unavailable(cx).map(|text| {
                div()
                    .text_color(t.ink3)
                    .text_step(NOTE_SIZE)
                    .line_height(px(NOTE_SIZE.size() * NOTE_LINE))
                    .child(text)
            }))
            .children(self.model_choice(cx).and_then(|decision| {
                match decision {
                    Decision::Chosen { effective, .. } => Some(
                        div()
                            .text_step(NOTE_SIZE)
                            .child(format!(
                                "{} · {}",
                                minicode_app_client::rules::accounts::harness_title_text(
                                    effective.harness.as_str()
                                ),
                                self.model_catalog(cx).map_or_else(
                                    || minicode_app_client::rules::models::model_id_name(
                                        &effective.model
                                    )
                                    .to_owned(),
                                    |catalog| catalog.display_name(&effective.model).to_owned(),
                                ),
                            ))
                            .into_any_element(),
                    ),
                    Decision::Empty { failures } => {
                        let reasons = failures
                            .into_iter()
                            .map(|failure| {
                                format!(
                                    "{}: {}",
                                    minicode_app_client::rules::accounts::harness_title_text(
                                        failure.harness.as_str()
                                    ),
                                    failure.message
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        Some(
                            alert(format!("No models available\n{reasons}").into())
                                .child(
                                    minibot_native::settings::action(
                                        "retry-side-chat-models",
                                        "Retry",
                                        t,
                                    )
                                    .on_click(
                                        cx.listener(|dialog, _, _, cx| {
                                            dialog.read_models(true, cx)
                                        }),
                                    ),
                                )
                                .into_any_element(),
                        )
                    }
                    Decision::ReadFailed { message } => Some(
                        alert(message.into())
                            .child(
                                minibot_native::settings::action(
                                    "retry-side-chat-models",
                                    "Retry",
                                    t,
                                )
                                .on_click(
                                    cx.listener(|dialog, _, _, cx| dialog.read_models(true, cx)),
                                ),
                            )
                            .into_any_element(),
                    ),
                    _ => None,
                }
            }))
            .child(
                div()
                    .line_height(px(INPUT_SIZE.size() * INPUT_LINE))
                    .child(TextInput::new(
                        "new-side-chat-input",
                        self.field.clone(),
                        InputLook::minibot(t)
                            .padded(px(PAD), px(PAD))
                            .text(INPUT_SIZE),
                    )),
            )
            .children(match &self.outcome {
                Some(Outcome::Refused(message)) => {
                    Some(alert(message.clone().into()).into_any_element())
                }
                Some(Outcome::Uncertain { .. }) => Some(
                    alert(MAY_HAVE_STARTED.into())
                        .child(
                            div()
                                .id("new-side-chat-retry")
                                .debug_selector(|| "new-side-chat-retry".to_owned())
                                .named(gpui::Role::Button, "Retry")
                                .pressable(t)
                                .flex()
                                .flex_none()
                                .items_center()
                                .h(px(RETRY_HEIGHT))
                                .px(px(PAD))
                                .rounded_full()
                                .border(px(QUIET_RING))
                                .border_color(quiet_ring)
                                .text_color(t.ink)
                                .text_step(RETRY_SIZE)
                                .font_weight(FontWeight(620.))
                                .cursor_pointer()
                                .on_click(cx.listener(|dialog, _, _, cx| dialog.start(true, cx)))
                                .child("Retry"),
                        )
                        .into_any_element(),
                ),
                _ => None,
            })
            .child(
                div().flex().justify_end().child(
                    div()
                        .id("new-side-chat-start")
                        .debug_selector(|| "new-side-chat-start".to_owned())
                        .named(gpui::Role::Button, START)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(BUTTON_HEIGHT))
                        .px(px(PAD))
                        .rounded_full()
                        .bg(t.ink)
                        .text_color(t.bg_solid)
                        .text_step(BUTTON_SIZE)
                        .font_weight(FontWeight(620.))
                        .whitespace_nowrap()
                        .when(!startable, |button| button.opacity(DISABLED))
                        .when(startable, |button| {
                            button
                                .pressable(t)
                                .cursor_pointer()
                                .on_click(cx.listener(|dialog, _, _, cx| dialog.start(false, cx)))
                        })
                        .child(Icon::new(
                            LucideIcon::GitBranch,
                            px(BUTTON_ICON),
                            t.bg_solid,
                        ))
                        .child(START),
                ),
            );
        div()
            .id("new-side-chat")
            .debug_selector(|| "new-side-chat".to_owned())
            .w_full()
            .max_w(px(WIDTH))
            .rounded(t.r_xl)
            .bg(t.overlay)
            .shadow(t.shadow_lg.clone())
            .text_color(t.ink)
            .font_family(t.font_ui)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(head)
            .child(body)
    }
}

impl Render for NewSideChat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return div().into_any_element();
        };
        let t = minibot_tokens(cx).clone();
        let settings = Modal {
            id: "new-side-chat".into(),
            scrim: t.dialog_backdrop,
            ease: t.ease,
            motion: Motion::Fade,
            blur: None,
            phase: shown.phase,
            opening: 0,
        };
        let sheet = self.sheet(&t, cx);
        let trap = focus::trapped("new-side-chat-trap", window, cx);
        let this = cx.weak_entity();
        modal::modal(
            window,
            cx,
            settings,
            &self.modal_focus,
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(LAYER_PAD))
                .child(trap.w_full().max_w(px(WIDTH)).child(sheet)),
            move |window, cx| {
                let _gone = this.update(cx, |dialog, cx| dialog.close(window, cx));
            },
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext};
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_client::ClientOptions;
    use minicode_connection::minicode_protocol::ClientKind;

    use super::*;

    #[gpui::test]
    fn the_dialog_keeps_its_width_when_its_content_is_narrow(cx: &mut TestAppContext) {
        cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
        let runtime = minicode_connection::runtime().expect("runtime");
        let handle = runtime.handle().clone();
        let live = cx.new(|cx| Live::new(None, &handle, cx));
        let (dialog, cx) = cx.add_window_view(|_, cx| NewSideChat::new(live, cx));
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
        cx.update(|window, cx| dialog.update(cx, |dialog, cx| dialog.open(window, cx)));
        cx.run_until_parked();
        let sheet = cx
            .debug_bounds("new-side-chat")
            .expect("the dialog is drawn");
        assert_eq!(sheet.size.width, gpui::px(WIDTH));
    }

    #[gpui::test]
    fn finishing_setup_names_the_chosen_machine(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let runtime = minicode_connection::runtime().expect("runtime");
        let machines = cx.new(|cx| {
            let mut machines = Machines::new(
                runtime.handle().clone(),
                ClientOptions {
                    device: None,
                    version: None,
                    stamp: None,
                    id: "minibot-new-side-chat-test".into(),
                    kind: ClientKind::Desktop,
                    name: "Mini".into(),
                    app: None,
                    grant: None,
                    features: Vec::new(),
                    observer: None,
                },
            );
            machines.connect_url(MachineId::local(), "ws://127.0.0.1:9/ws", "00", cx);
            machines
        });
        let watched = machines.clone();
        let live = cx.new(|cx| Live::on_machine(watched, MachineId::local(), cx));
        let dialog = cx.new(|cx| NewSideChat::new(live, cx));
        cx.run_until_parked();
        let note = |cx: &mut TestAppContext| cx.read(|cx| dialog.read(cx).unavailable(cx));
        assert_eq!(
            note(cx).as_deref(),
            Some("Finish setting up Mini on This Mac first.")
        );
        let identity = cx.new(|cx| MachineIdentity::connected(&machines, &MachineId::local(), cx));
        cx.update(|cx| {
            identity.update(cx, |identity, _| identity.name = Some("Studio".into()));
            dialog.update(cx, |dialog, cx| dialog.set_machine(Some(identity), cx));
        });
        assert_eq!(
            note(cx).as_deref(),
            Some("Finish setting up Mini on Studio first.")
        );
    }
}
