use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, Global, IntoElement, ParentElement,
    Pixels, Render, Role, SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use minibot_native::model_picker::{ModelChoice, ModelPicker, ModelPickerEvent, tier_ink};
use minibot_native::pressable::Pressable;
use minibot_native::settings::dialog;
use minicode_connection::minicode_protocol::sessions::HostModelCatalog;
use minicode_minibot_logic::rules::agent_options::switch_question;
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::locator::{Target, locator};
use minicode_ui::modal::{Modal, ModalFocus, Motion, Phase};
use minicode_ui::popover::Side;
use minicode_ui::type_scale::{PX_13, PX_15, TypeScaled};
use minicode_ui::{Icon, LucideIcon, harness_mark, minibot_tokens};

pub use self::fit::PillFit;
use self::fit::{BOLT, CHEVRON, GAP, MARK, PAD_LEFT, PAD_RIGHT, PillWidths, pill_fit};
use crate::app::{card_ring, glass};
use crate::composer::{COMPOSER_GLASS, unavailable};
use crate::live::Live;
use crate::session_agent::SessionAgent;

pub const PILL: &str = "model-pill";
pub(crate) const PILL_HEIGHT: f32 = 62.;
const DISABLED_OPACITY: f32 = 0.45;

gpui::actions!(minibot_model, [OpenAccounts]);

pub(crate) fn catalog_failure(
    live: Entity<Live>,
    failure: minicode_app_client::rules::model_availability::Failure,
    t: &MiniTokens,
) -> AnyElement {
    let title = minicode_app_client::rules::accounts::harness_title_text(failure.harness.as_str());
    let sign_in = failure.action == minicode_app_client::rules::model_availability::Action::SignIn;
    div()
        .flex()
        .gap_2()
        .text_step(PX_13)
        .text_color(t.attn)
        .child(format!("{title}: {}", failure.message))
        .child(
            minibot_native::settings::action(
                "retry-composer-models",
                if sign_in { "Sign in" } else { "Retry" },
                t,
            )
            .on_click(move |_, window, cx| {
                if sign_in {
                    window.dispatch_action(Box::new(OpenAccounts), cx);
                } else {
                    live.update(cx, |live, cx| live.read_models(true, cx));
                }
            }),
        )
        .into_any_element()
}

pub struct ShowModelPicker(pub bool);

impl Global for ShowModelPicker {}

fn shown(cx: &App) -> bool {
    cx.try_global::<ShowModelPicker>().is_none_or(|show| show.0)
}

fn accessible_name(picker: &ModelPicker) -> SharedString {
    let name = picker.current().map(|model| model.name).unwrap_or_default();
    SharedString::from(format!("Model: {name}"))
}

pub struct ModelPill {
    live: Entity<Live>,
    agent: Entity<SessionAgent>,
    picker: Entity<ModelPicker>,
    dialog_focus: ModalFocus,
    dialog_shown: bool,
    fit: PillFit,
    _watch: Vec<Subscription>,
}

impl ModelPill {
    pub fn new(live: Entity<Live>, cx: &mut Context<Self>) -> Self {
        let agent = SessionAgent::shared(&live, cx);
        let picker = cx.new(|cx| ModelPicker::new("composer", Side::Top, cx));
        let watch = vec![
            cx.observe(&agent, |pill, _, cx| {
                pill.sync_models(cx);
                pill.sync(cx);
            }),
            cx.observe(&live, |pill, _, cx| pill.sync(cx)),
            cx.observe_global::<ShowModelPicker>(|pill, cx| pill.sync(cx)),
            cx.subscribe(&picker, |pill, _, event: &ModelPickerEvent, cx| {
                match event.clone() {
                    ModelPickerEvent::Model(model) => {
                        pill.agent.update(cx, |agent, cx| agent.pick(&model, cx))
                    }
                    ModelPickerEvent::Settings(values) => pill
                        .agent
                        .update(cx, |agent, cx| agent.set_settings(values, cx)),
                }
                cx.notify();
            }),
        ];
        let mut pill = Self {
            live,
            agent,
            picker,
            dialog_focus: ModalFocus::new(cx),
            dialog_shown: false,
            fit: PillFit::WHOLE,
            _watch: watch,
        };
        pill.sync_models(cx);
        pill.sync(cx);
        pill
    }

    fn sync_models(&mut self, cx: &mut Context<Self>) {
        let held = {
            let options = self.agent.read(cx).options();
            let picker = self.picker.read(cx);
            options.map_or_else(
                || picker.holds(&HostModelCatalog::default(), &[]),
                |options| picker.holds(&options.catalog, &options.harnesses),
            )
        };
        if held {
            return;
        }
        let (catalog, harnesses) = self
            .agent
            .read(cx)
            .options()
            .map(|options| (options.catalog.clone(), options.harnesses.clone()))
            .unwrap_or_default();
        self.picker
            .update(cx, |picker, cx| picker.set_models(&catalog, &harnesses, cx));
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let choice = self.agent.read(cx).shown(cx).map(|agent| ModelChoice {
            harness: agent.harness,
            model: agent.model,
            values: agent.model_settings,
        });
        let enabled = !self.disabled(cx);
        self.picker.update(cx, |picker, cx| {
            picker.set_choice(choice, cx);
            picker.set_enabled(enabled, cx);
        });
        cx.notify();
    }

    fn disabled(&self, cx: &App) -> bool {
        unavailable(self.live.read(cx))
            || self.live.read(cx).model_failure(cx).is_some()
            || self.agent.read(cx).options().is_none()
    }

    pub fn visible(&self, cx: &App) -> bool {
        shown(cx) && self.agent.read(cx).row(cx).is_some()
    }

    pub fn fit(&self) -> PillFit {
        self.fit
    }

    pub fn set_fit(&mut self, fit: PillFit) {
        self.fit = fit;
    }

    pub fn fit_for(
        &self,
        room: Pixels,
        budget: Pixels,
        gap: Pixels,
        window: &Window,
        cx: &App,
    ) -> PillFit {
        let Some(face) = self.picker.read(cx).face() else {
            return PillFit::WHOLE;
        };
        let t = minibot_tokens(cx);
        let widths = PillWidths {
            name: text_width(
                &face.name,
                t.font_ui,
                FontWeight::MEDIUM,
                PX_15.px(),
                window,
            ),
            effort: face.effort.map(|(effort, _)| {
                text_width(&effort, t.font_ui, FontWeight::NORMAL, PX_13.px(), window)
            }),
            fast: face.fast,
        };
        pill_fit(&widths, room, budget, gap)
    }

    pub fn error(&self, cx: &App) -> Option<String> {
        self.agent.read(cx).error.clone()
    }

    pub fn uncertain(&self, cx: &App) -> bool {
        self.agent.read(cx).uncertain.is_some()
    }

    pub fn retry(&self, cx: &mut Context<Self>) {
        self.agent.update(cx, |agent, cx| agent.retry(cx));
    }

    #[cfg(test)]
    pub fn picker(&self) -> &Entity<ModelPicker> {
        &self.picker
    }

    fn modal_settings(&self, t: &MiniTokens) -> Modal {
        Modal {
            id: "model-pill-dialog".into(),
            scrim: t.dialog_backdrop,
            ease: t.ease,
            motion: Motion::Fade,
            blur: None,
            phase: Phase::Entering,
            opening: 0,
        }
    }

    fn switch_dialog(
        &self,
        t: &MiniTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let agent = self.agent.read(cx);
        let next = agent.switching.as_ref()?;
        let live = self.live.read(cx);
        let home = live
            .profile
            .as_ref()
            .filter(|profile| {
                profile.home.as_ref().map(|home| home.session_id.as_str()) == live.home_id()
            })
            .map(|profile| profile.name.as_str());
        let question = switch_question(next.harness.as_str(), home);
        let card = dialog::confirm(
            dialog::Ids {
                card: "model-switch-dialog",
                cancel: "cancel-model-switch",
                yes: "confirm-model-switch",
            },
            &dialog::Confirm {
                title: question.title.to_string(),
                body: question.body.to_string(),
                yes: "Switch".into(),
                danger: false,
                error: None,
            },
            t,
            cx.listener(|pill, _, _, cx| {
                pill.agent.update(cx, |agent, cx| agent.cancel_switch(cx))
            }),
            cx.listener(|pill, _, _, cx| {
                pill.agent.update(cx, |agent, cx| agent.confirm_switch(cx))
            }),
        );
        let this = cx.weak_entity();
        Some(dialog::modal(
            card,
            dialog::Shown {
                modal: self.modal_settings(t),
                focus: &self.dialog_focus,
                trap: "model-pill-trap",
            },
            window,
            cx,
            move |_, cx| {
                let _gone = this.update(cx, |pill, cx| {
                    pill.agent.update(cx, |agent, cx| agent.cancel_switch(cx))
                });
            },
        ))
    }

    fn pill(&self, t: &MiniTokens, cx: &mut Context<Self>) -> AnyElement {
        let picker = self.picker.read(cx);
        let face = picker.face();
        let open = picker.is_open();
        let anchor = picker.anchor();
        let disabled = self.disabled(cx);
        let label = accessible_name(picker);
        let fit = self.fit;
        let hover = t.glass_pill_hover;
        let radius = t.r_xl;
        let mut shadow = vec![card_ring(t)];
        shadow.extend(t.shadow_float.iter().cloned());
        div()
            .id(PILL)
            .debug_selector(|| PILL.to_owned())
            .named(Role::Button, label.clone())
            .children(locator(cx, Target::Press, Some(PILL.into()), label))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(GAP))
            .h(px(PILL_HEIGHT))
            .pl(px(PAD_LEFT))
            .pr(px(PAD_RIGHT))
            .rounded(radius)
            .shadow(shadow)
            .child(glass(t.surface.opacity(COMPOSER_GLASS), radius))
            .child(anchor.probe())
            .when(open, |pill| pill.bg(hover))
            .children(
                face.as_ref()
                    .map(|face| harness_mark(&face.harness, px(MARK), t.ink)),
            )
            .children(face.as_ref().zip(fit.name()).map(|(face, name)| {
                div()
                    .min_w_0()
                    .max_w(name)
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_step(PX_15)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.ink)
                    .child(face.name.clone())
            }))
            .children(
                face.as_ref()
                    .filter(|_| fit.effort())
                    .and_then(|face| face.effort.clone())
                    .map(|(effort, tier)| {
                        div()
                            .debug_selector(|| "model-pill-effort".to_owned())
                            .whitespace_nowrap()
                            .text_step(PX_13)
                            .text_color(tier_ink(tier, t).unwrap_or(t.ink3))
                            .child(effort)
                    }),
            )
            .children(
                face.as_ref()
                    .filter(|face| face.fast && fit.effort())
                    .map(|_| Icon::new(LucideIcon::Zap, px(BOLT), t.accent)),
            )
            .child(Icon::new(LucideIcon::ChevronDown, px(CHEVRON), t.ink3))
            .when(disabled, |pill| pill.opacity(DISABLED_OPACITY))
            .when(!disabled, |pill| {
                pill.cursor_pointer()
                    .pressable(t)
                    .hover(move |pill| pill.bg(hover))
                    .on_click(cx.listener(|pill, _, window, cx| {
                        pill.picker
                            .update(cx, |picker, cx| picker.toggle(window, cx))
                    }))
            })
            .into_any_element()
    }
}

impl Render for ModelPill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible(cx) {
            return div().into_any_element();
        }
        let t = minibot_tokens(cx).clone();
        let pill = self.pill(&t, cx);
        let switch = self.switch_dialog(&t, window, cx);
        let dialog_shown = switch.is_some();
        if dialog_shown && !self.dialog_shown {
            self.dialog_focus.enter_after_frame(window, cx);
        }
        self.dialog_shown = dialog_shown;
        div()
            .flex()
            .flex_none()
            .child(pill)
            .child(self.picker.clone())
            .children(switch)
            .into_any_element()
    }
}

fn text_width(
    text: &str,
    family: &'static str,
    weight: FontWeight,
    size: Pixels,
    window: &Window,
) -> Pixels {
    let run = gpui::TextRun {
        len: text.len(),
        font: gpui::Font {
            weight,
            ..gpui::font(family)
        },
        color: gpui::Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_owned().into(), size, &[run], None)
        .width
}

#[path = "model_pill_fit.rs"]
mod fit;

#[cfg(test)]
#[path = "model_pill_tests.rs"]
mod tests;
