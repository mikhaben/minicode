use std::rc::Rc;

use gpui::{
    App, BoxShadow, Context, Entity, ExternalPaths, Focusable, FontWeight, IntoElement,
    ParentElement, PathPromptOptions, Pixels, Render, Role, Styled, Subscription, Task, Window,
    div, point, prelude::*, px,
};
use minicode_app_client::rules::composer_action::{
    ComposerPrimaryAction, ComposerPrimaryInput, composer_primary_action,
};
use minicode_app_client::rules::escape_stop::{
    EscapeStopDecision, EscapeStopTarget, same_escape_stop_turn,
};
use minicode_connection::minicode_protocol::sessions::SessionStatus;
use minicode_ui::drop_light::{DropLight, Palette, Payload};
use minicode_ui::field::Paste;
use minicode_ui::locator::{Target, locator};
use minicode_ui::modal::{self, Phase};
use minicode_ui::popover::AnchorSlot;
use minicode_ui::viewer::Viewing;
use minicode_ui::{Field, FieldEvent, FieldKind, Icon, LucideIcon};

use crate::app::{card_ring, glass};
use crate::conversation::pill_button;
use crate::draft_files::{self, DraftFile, FileAction, UPLOAD_FAILED};
pub use crate::drafts::{DraftKey, DraftStore};
use crate::escape_stop::{self, EscapeStop};
use crate::live::{Live, Outcome, RequestOutcome, STOP, Status};
use crate::model_pill::{ModelPill, PillFit};
use crate::viewer;
use minibot_native::background::BackgroundStops;
use minibot_native::pressable::Pressable;
use minicode_ui::a11y::Named;
use minicode_ui::minibot_tokens;
use minicode_ui::type_scale::{PX_13, PX_15, TextStep, TypeScaled};

const PROMPT: &str = "Message";
const UNAVAILABLE: &str = "Conversation unavailable";
const FIELD_LINE_HEIGHT: f32 = 22.;
const FIELD_MAX_HEIGHT: f32 = 136.;
const ROUND_BUTTON: f32 = 46.;
pub(crate) const COMPOSER_GLASS: f32 = 0.82;
const ICON_SIZE: f32 = 18.;
const STOP_SQUARE: f32 = 15.;
const STOP_RADIUS: f32 = 3.;
const ARMED_RING: f32 = 4.;
const ARMED_RING_OPACITY: f32 = 0.18;
const TALL_BUTTON: f32 = 40.;
const FIELD_TEXT: TextStep = PX_15;
const ATTACH_ICON: f32 = 20.;
const NO_CONNECTIONS: &str = "Machine connections are unavailable here";
const PILL_GAP: f32 = 8.;
const CARD_PAD: f32 = 8.;
const CONTROL_GAP: f32 = 4.;
const FIELD_MIN: f32 = 48.;
const INPUT_MIN: f32 = 2. * ROUND_BUTTON + 2. * CARD_PAD + 2. * CONTROL_GAP + FIELD_MIN;

pub struct Composer {
    drafts: Entity<DraftStore>,
    shown: Option<DraftKey>,
    field: Entity<Field>,
    live: Entity<Live>,
    stops: Option<(Entity<BackgroundStops>, Subscription)>,
    prompt: (String, bool),
    stopped: Option<EscapeStopTarget>,
    model: Entity<ModelPill>,
    drop_light: Entity<DropLight>,
    lane: AnchorSlot,
    column: AnchorSlot,
    uploading: bool,
    notice: Option<String>,
    viewing: Option<Viewing>,
    viewer_focus: minicode_ui::modal::ModalFocus,
    tall: bool,
    one_row: Pixels,
    _viewer_leave: Option<Task<()>>,
}

pub fn prompt(live: &Live) -> String {
    let home = live.profile.as_ref().filter(|profile| {
        profile.home.as_ref().map(|home| home.session_id.as_str()) == live.home_id()
    });
    match home {
        Some(profile) => format!("{PROMPT} {}", profile.name),
        None => PROMPT.to_owned(),
    }
}

pub fn unavailable(live: &Live) -> bool {
    let retrying = live
        .retrying
        .as_ref()
        .is_some_and(|retry| matches!(retry.outcome, Outcome::Pending | Outcome::Uncertain { .. }));
    live.home_id().is_none() || !matches!(live.status, Status::Open { .. }) || retrying
}

fn can_wait(live: &Live) -> bool {
    matches!(
        live.status,
        Status::Connecting | Status::Reconnecting { .. }
    ) && live.environment().is_some()
        && live.home_id().is_some()
        && live.ended.is_none()
        && live.retrying.is_none()
        && !live.home.as_ref().is_some_and(|home| home.archived)
}

fn sending(live: &Live) -> bool {
    live.sending.as_ref().is_some_and(|sending| {
        matches!(
            sending.outcome,
            Outcome::Pending | Outcome::Uncertain { .. }
        )
    })
}

fn draft_key(live: &Live) -> Option<DraftKey> {
    let (environment, session) = live.environment().zip(live.home_id())?;
    Some(DraftKey {
        environment: environment.to_owned(),
        session: session.to_owned(),
    })
}

fn stop_title(armed: bool) -> &'static str {
    if armed { "Stop (Esc again)" } else { "Stop" }
}

fn placeholder((prompt, unavailable): &(String, bool)) -> String {
    if *unavailable {
        UNAVAILABLE.to_owned()
    } else {
        prompt.clone()
    }
}

impl Composer {
    #[cfg(test)]
    pub fn shown_text(&self, cx: &App) -> String {
        self.shown.as_ref().map_or_else(String::new, |key| {
            self.drafts.read(cx).drafts.text(key).to_owned()
        })
    }

    pub fn new(
        live: Entity<Live>,
        drafts: Entity<DraftStore>,
        window: &mut Window,
        cx: &mut Context<Composer>,
    ) -> Composer {
        let prompt = (
            prompt(live.read(cx)),
            unavailable(live.read(cx)) && !can_wait(live.read(cx)),
        );
        let shown = draft_key(live.read(cx));
        let text = shown
            .as_ref()
            .map_or("", |key| drafts.read(cx).drafts.text(key))
            .to_owned();
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_placeholder(placeholder(&prompt), cx);
            field.set_label(prompt.0.clone());
            field.set_height_range(px(FIELD_LINE_HEIGHT), px(FIELD_MAX_HEIGHT), cx);
            field.set_text(text, cx);
            field
        });
        window.focus(&field.focus_handle(cx), cx);
        cx.subscribe(&field, |composer, field, event: &FieldEvent, cx| {
            match event {
                FieldEvent::Changed => {
                    if let Some(key) = composer.shown.clone() {
                        let text = field.read(cx).text().to_owned();
                        composer
                            .drafts
                            .update(cx, |store, _| store.drafts.set(&key, text));
                    }
                }
                FieldEvent::Submit => {
                    composer.send(cx);
                }
                FieldEvent::SubmitSecondary => {}
            }
            cx.notify();
        })
        .detach();
        cx.observe(&drafts, |composer, _, cx| composer.show_draft(cx))
            .detach();
        cx.observe(&live, |composer, _, cx| composer.follow(cx))
            .detach();
        let catalogs = minicode_connection::model_catalogs::ModelCatalogs::shared(cx);
        cx.observe(&catalogs, |_, _, cx| cx.notify()).detach();
        cx.observe_global::<EscapeStop>(|_, cx| cx.notify())
            .detach();
        let model = cx.new(|cx| ModelPill::new(live.clone(), cx));
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        Composer {
            drafts,
            shown,
            field,
            live,
            stops: None,
            prompt,
            stopped: None,
            model,
            drop_light: cx.new(|_| DropLight::new(|cx| Palette::minibot(minibot_tokens(cx)))),
            lane: AnchorSlot::default(),
            column: AnchorSlot::default(),
            uploading: false,
            notice: None,
            viewing: None,
            viewer_focus: minicode_ui::modal::ModalFocus::new(cx),
            tall: false,
            one_row: Pixels::ZERO,
            _viewer_leave: None,
        }
    }

    pub fn lane(&self) -> AnchorSlot {
        self.lane.clone()
    }

    fn pill_fit(&self, window: &Window, cx: &App) -> PillFit {
        let column = self.column.bounds();
        let room = column
            .zip(self.lane.bounds())
            .map_or(Pixels::ZERO, |(column, lane)| column.left() - lane.left());
        let budget = column.map_or(Pixels::MAX, |column| {
            column.size.width - px(PILL_GAP + INPUT_MIN)
        });
        self.model
            .read(cx)
            .fit_for(room, budget, px(PILL_GAP), window, cx)
    }

    pub fn set_stops(&mut self, stops: Option<Entity<BackgroundStops>>, cx: &mut Context<Self>) {
        if self.stops.as_ref().map(|(held, _)| held) == stops.as_ref() {
            return;
        }
        self.stops = stops.map(|stops| {
            let watch = cx.observe(&stops, |_, _, cx| cx.notify());
            (stops, watch)
        });
    }

    #[cfg(test)]
    pub fn live(&self) -> &Entity<Live> {
        &self.live
    }

    #[cfg(test)]
    pub fn placeholder(&self, cx: &gpui::App) -> String {
        self.field.read(cx).placeholder().to_owned()
    }

    #[cfg(test)]
    pub fn field_text(&self, cx: &gpui::App) -> String {
        self.field.read(cx).text().to_owned()
    }

    pub fn focus_field(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.field.focus_handle(cx), cx);
    }

    #[cfg(test)]
    pub fn field_focused(&self, window: &Window, cx: &App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }

    fn key(&self, cx: &Context<Composer>) -> Option<DraftKey> {
        draft_key(self.live.read(cx))
    }

    fn locked(&self, cx: &App) -> bool {
        sending(self.live.read(cx)) || self.uploading
    }

    fn show_draft(&mut self, cx: &mut Context<Composer>) {
        let text = self
            .shown
            .as_ref()
            .map_or("", |key| self.drafts.read(cx).drafts.text(key))
            .to_owned();
        if self.field.read(cx).text() != text {
            self.field.update(cx, |field, cx| field.set_text(text, cx));
        }
        cx.notify();
    }

    fn follow(&mut self, cx: &mut Context<Composer>) {
        let live_entity = self.live.clone();
        live_entity.update(cx, |live, cx| live.read_models(false, cx));
        let live = self.live.read(cx);
        let prompt = (prompt(live), unavailable(live) && !can_wait(live));
        if prompt != self.prompt {
            self.field.update(cx, |field, cx| {
                field.set_placeholder(placeholder(&prompt), cx);
                field.set_label(prompt.0.clone());
            });
            self.prompt = prompt;
        }
        let key = self.key(cx);
        if key != self.shown {
            self.shown = key;
            self.show_draft(cx);
        }
        cx.notify();
    }

    fn background(&self, cx: &App) -> (bool, bool) {
        let Some((stops, _)) = &self.stops else {
            return (false, false);
        };
        let stops = stops.read(cx);
        (stops.waiting(), stops.waiting() && stops.blocked())
    }

    fn escape_target(&self, cx: &App) -> Option<EscapeStopTarget> {
        let live = self.live.read(cx);
        let (waiting, blocked) = self.background(cx);
        let run = live.active_run();
        if unavailable(live) || blocked || (run.is_none() && !waiting) {
            return None;
        }
        Some(EscapeStopTarget {
            session_id: live.home_id()?.to_owned(),
            run_id: run.map(str::to_owned),
        })
    }

    pub fn escape(&mut self, cx: &mut Context<Composer>) {
        let Some(target) = self.escape_target(cx) else {
            self.stopped = None;
            return;
        };
        if let Some(stopped) = &self.stopped {
            if same_escape_stop_turn(stopped, &target) && !self.stop_refused(cx) {
                return;
            }
            self.stopped = None;
        }
        match escape_stop::decide(&target, cx) {
            EscapeStopDecision::Stop => {
                escape_stop::disarm(cx);
                if self.stop(cx) {
                    self.stopped = Some(target);
                }
            }
            EscapeStopDecision::Arm => escape_stop::arm(target, cx),
        }
    }

    fn stop_refused(&self, cx: &App) -> bool {
        matches!(
            self.live.read(cx).requests.get(STOP),
            Some(RequestOutcome::Refused(_) | RequestOutcome::Gone)
        )
    }

    fn stop(&mut self, cx: &mut Context<Composer>) -> bool {
        let (waiting, _) = self.background(cx);
        match &self.stops {
            Some((stops, _)) if waiting => {
                stops.update(cx, |stops, cx| stops.ask(cx));
                false
            }
            _ => self.live.update(cx, |live, cx| {
                let sent = live.home.is_some();
                live.stop(cx);
                sent
            }),
        }
    }

    pub fn type_and_send(&mut self, text: String, cx: &mut Context<Composer>) -> bool {
        let Some(key) = self.shown.clone() else {
            return false;
        };
        self.field
            .update(cx, |field, cx| field.set_text(text.clone(), cx));
        self.drafts
            .update(cx, |store, _| store.drafts.set(&key, text));
        self.send(cx)
    }

    pub fn add(&mut self, incoming: Vec<DraftFile>, cx: &mut Context<Composer>) {
        let Some(key) = self.shown.clone() else {
            return;
        };
        if incoming.is_empty() || unavailable(self.live.read(cx)) {
            return;
        }
        let decoding: Vec<_> = incoming
            .iter()
            .filter_map(|file| Some((file.id.clone(), draft_files::decode_photo(file, cx)?)))
            .collect();
        let local = self.local_files(cx);
        let (files, warning) =
            draft_files::add(self.drafts.read(cx).drafts.files(&key), incoming, local);
        self.drafts.update(cx, |store, cx| {
            store.drafts.set_files(&key, files);
            cx.notify();
        });
        self.notice = warning;
        for (id, decoding) in decoding {
            let drafts = self.drafts.downgrade();
            cx.spawn(async move |_, cx| {
                if let Some(photo) = decoding.await {
                    let _gone = drafts.update(cx, |store, cx| {
                        store.drafts.photo(&id, photo);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn takes_drop(&self, cx: &App) -> bool {
        self.shown.is_some()
            && !unavailable(self.live.read(cx))
            && !self
                .live
                .read(cx)
                .home
                .as_ref()
                .is_some_and(|home| home.session.parent_session_id.is_some())
    }

    fn local_files(&self, cx: &App) -> bool {
        self.live
            .read(cx)
            .machine()
            .is_some_and(|(_, id)| id == minicode_connection::machines::MachineId::local())
    }

    fn remove(&mut self, id: &str, window: &mut Window, cx: &mut Context<Composer>) {
        let Some(key) = self.shown.clone() else {
            return;
        };
        let files = self
            .drafts
            .read(cx)
            .drafts
            .files(&key)
            .iter()
            .filter(|file| file.id != id)
            .cloned()
            .collect();
        self.drafts.update(cx, |store, cx| {
            store.drafts.set_files(&key, files);
            cx.notify();
        });
        self.notice = None;
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _gone = this.update_in(cx, |composer, window, cx| {
                composer.add(draft_files::from_paths(&paths), cx);
                window.focus(&composer.field.focus_handle(cx), cx);
            });
        })
        .detach();
    }

    fn paste(&mut self, cx: &mut Context<Composer>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let (files, text) = match minicode_ui::draft_files::clipboard::pasted_message(&item) {
            Some((text, files)) => (files, Some(text)),
            None => (draft_files::pasted(&item), None),
        };
        if files.is_empty() {
            return false;
        }
        if let Some(text) = text {
            self.field
                .update(cx, |field, cx| field.insert_text(&text, cx));
        }
        self.add(files, cx);
        true
    }

    fn open_photo(&mut self, file: &DraftFile, window: &mut Window, cx: &mut Context<Composer>) {
        let Some(key) = self.shown.as_ref() else {
            return;
        };
        let files = self.drafts.read(cx).drafts.files(key);
        let Some(gallery) = minicode_ui::draft_files::gallery(files, &file.id, None) else {
            return;
        };
        self._viewer_leave = None;
        self.viewing = Some(Viewing::new(gallery, cx.background_executor().now()));
        self.viewer_focus.focus(window, cx);
        cx.notify();
    }

    fn close_photo(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let Some(viewing) = &mut self.viewing else {
            return;
        };
        viewing.phase = Phase::Leaving;
        viewing.since = cx.background_executor().now();
        window.focus(&self.field.focus_handle(cx), cx);
        let leave = modal::transition(viewer::look(minibot_tokens(cx)).motion, cx);
        self._viewer_leave = Some(cx.spawn(async move |composer, cx| {
            cx.background_executor().timer(leave).await;
            let _gone = composer.update(cx, |composer, cx| {
                composer.viewing = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn send(&mut self, cx: &mut Context<Composer>) -> bool {
        let Some(key) = self.shown.clone() else {
            return false;
        };
        let drafts = &self.drafts.read(cx).drafts;
        let text = drafts.text(&key).trim().to_owned();
        let files = drafts.files(&key).to_vec();
        let revision = drafts.revision(&key);
        if (text.is_empty() && files.is_empty())
            || self.uploading
            || self.field.read(cx).is_composing()
            || (unavailable(self.live.read(cx))
                && !(files.is_empty() && can_wait(self.live.read(cx))))
            || !self.live.read(cx).can_send()
            || self.live.read(cx).model_failure(cx).is_some()
        {
            return false;
        }
        if files.is_empty() {
            let Some(send_id) = self.live.update(cx, |live, cx| live.send(text, cx)) else {
                return false;
            };
            let live = self.live.clone();
            self.drafts.update(cx, |store, cx| {
                store.submit(&key, send_id, revision, Vec::new(), &live, cx)
            });
            return true;
        }
        let Some((machines, machine)) = self.live.read(cx).machine() else {
            self.notice = Some(NO_CONNECTIONS.to_owned());
            cx.notify();
            return false;
        };
        self.uploading = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut attachments = Vec::with_capacity(files.len());
            for file in &files {
                match draft_files::upload(machines.clone(), machine.clone(), file.clone(), cx).await
                {
                    Ok(attachment) => attachments.push(attachment),
                    Err(error) => {
                        let _gone = this.update(cx, |composer, cx| {
                            composer.uploading = false;
                            composer.notice = Some(format!("{UPLOAD_FAILED}: {error}"));
                            cx.notify();
                        });
                        return;
                    }
                }
            }
            let _gone = this.update(cx, |composer, cx| {
                composer.uploading = false;
                let sent = composer
                    .live
                    .update(cx, |live, cx| live.send_with(text, attachments, cx));
                if let Some(send_id) = sent {
                    let ids = files.iter().map(|file| file.id.clone()).collect();
                    let live = composer.live.clone();
                    composer.drafts.update(cx, |store, cx| {
                        store.submit(&key, send_id, revision, ids, &live, cx)
                    });
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = minibot_tokens(cx).clone();
        let t = &t;
        let (files, text) = self.shown.as_ref().map_or_else(Default::default, |key| {
            let drafts = &self.drafts.read(cx).drafts;
            (drafts.files(key).to_vec(), drafts.text(key).to_owned())
        });
        let files: Vec<DraftFile> = files;
        let text = text.as_str();
        if !self.tall
            && let Some(bounds) = self.field.read(cx).text_bounds()
        {
            self.one_row = bounds.size.width;
        }
        let broken = text.contains('\n');
        let wide = !broken
            && self.one_row > Pixels::ZERO
            && line_width(text, t.ink, window) > self.one_row;
        let tall = !files.is_empty() || broken || wide;
        self.tall = tall;
        let empty = text.trim().is_empty() && files.is_empty();
        let live = self.live.read(cx);
        let closed = unavailable(live);
        let waiting_message = live.waiting_message().map(str::to_owned);
        let locked = self.locked(cx);
        let running = live
            .home
            .as_ref()
            .is_some_and(|home| home.status == SessionStatus::Running);
        let alert = match live.sending.as_ref().map(|sending| &sending.outcome) {
            Some(Outcome::Uncertain { .. }) => Some((
                "The message may have been sent. Retry to confirm.".to_owned(),
                true,
            )),
            Some(Outcome::Refused(message)) => Some((message.clone(), false)),
            Some(Outcome::Pending) | None => live
                .follow_up_notice()
                .map(|notice| (notice.to_owned(), false)),
        };
        let model_failure = live.model_failure(cx);
        let can_submit = (!closed || (files.is_empty() && can_wait(live)))
            && live.can_send()
            && model_failure.is_none();
        let sendable = !empty && can_submit && !self.uploading;
        let (waiting, stop_blocked) = self.background(cx);
        let primary = composer_primary_action(ComposerPrimaryInput {
            disabled: live.home_id().is_none(),
            send_disabled: !can_submit,
            busy: live.busy(),
            waiting,
            has_value: !empty,
            allow_busy_submit: live.follow_up_notice().is_none(),
            ..Default::default()
        });
        let button = px(if tall { TALL_BUTTON } else { ROUND_BUTTON });
        let round = |id: &'static str, label: &'static str, fill| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .named(Role::Button, label)
                .children(locator(cx, Target::Press, Some(id.into()), label.into()))
                .size(button)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(fill)
        };
        let stop_primary = (running || waiting) && primary == ComposerPrimaryAction::Stop;
        let armed = self
            .escape_target(cx)
            .is_some_and(|target| escape_stop::armed(&target, cx));
        let stop = (stop_primary || armed).then(|| {
            round("stop", "Stop", t.ink)
                .tooltip(crate::rail::tip(stop_title(armed).into()))
                .when(stop_blocked, |stop| stop.opacity(0.45))
                .when(!stop_blocked, |stop| {
                    stop.cursor_pointer().pressable(t).on_click(cx.listener(
                        |composer, _, _, cx| {
                            escape_stop::disarm(cx);
                            composer.stop(cx);
                        },
                    ))
                })
                .when(armed, |stop| {
                    stop.shadow(vec![BoxShadow {
                        color: t.ink.opacity(ARMED_RING_OPACITY),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(ARMED_RING),
                        inset: false,
                    }])
                    .child(
                        div()
                            .debug_selector(|| "stop-armed".to_owned())
                            .text_step(PX_13)
                            .font_weight(FontWeight::BOLD)
                            .line_height(px(13.))
                            .text_color(t.bg)
                            .child("esc"),
                    )
                })
                .when(!armed, |stop| {
                    stop.child(
                        div()
                            .size(px(STOP_SQUARE))
                            .rounded(px(STOP_RADIUS))
                            .bg(t.bg),
                    )
                })
        });
        let send = (!stop_primary).then(|| {
            let sendable = sendable && primary == ComposerPrimaryAction::Send;
            round("send", "Send", t.send)
                .when(!sendable, |send| send.opacity(0.45))
                .when(sendable, |send| {
                    send.cursor_pointer().pressable(t).on_click(cx.listener(
                        |composer, _, _, cx| {
                            composer.send(cx);
                        },
                    ))
                })
                .child(Icon::new(LucideIcon::ArrowUp, px(ICON_SIZE), t.send_ink))
        });
        let alert = alert.map(|(message, retry)| {
            let live = self.live.clone();
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_step(PX_13)
                .text_color(t.attn)
                .child(message)
                .when(retry, |row| {
                    row.child(
                        pill_button(t, "retry".into(), "Retry", false)
                            .on_click(move |_, _, cx| live.update(cx, |live, cx| live.retry(cx))),
                    )
                })
        });
        let notices: Vec<_> = self
            .notice
            .clone()
            .into_iter()
            .map(|notice| (notice, false))
            .chain(
                self.model
                    .read(cx)
                    .error(cx)
                    .map(|notice| (notice, self.model.read(cx).uncertain(cx))),
            )
            .map(|(notice, retry)| {
                let model = self.model.clone();
                div()
                    .text_step(PX_13)
                    .text_color(t.attn)
                    .child(notice)
                    .when(retry, |row| {
                        row.child(
                            pill_button(t, "retry-model-change".into(), "Retry", false).on_click(
                                move |_, _, cx| model.update(cx, |model, cx| model.retry(cx)),
                            ),
                        )
                    })
            })
            .collect();
        let hover = t.sunk;
        let hover_ink = t.ink;
        let attach = round("attach", "Attach files", gpui::transparent_black())
            .when(closed, |attach| attach.opacity(0.45))
            .when(!closed, |attach| {
                attach
                    .cursor_pointer()
                    .pressable(t)
                    .hover(move |attach| attach.bg(hover).text_color(hover_ink))
                    .on_click(cx.listener(|composer, _, window, cx| composer.pick(window, cx)))
            })
            .child(Icon::new(LucideIcon::Plus, px(ATTACH_ICON), t.ink2));
        let pill = self.model.read(cx).visible(cx).then(|| self.model.clone());
        let fit = if pill.is_some() {
            let fit = self.pill_fit(window, cx);
            self.model.update(cx, |pill, _| pill.set_fit(fit));
            cx.defer_in(window, |composer, window, cx| {
                if composer.model.read(cx).fit() != composer.pill_fit(window, cx) {
                    cx.notify();
                }
            });
            fit
        } else {
            PillFit::WHOLE
        };
        let this = cx.entity().downgrade();
        let open: FileAction = Rc::new({
            let this = this.clone();
            move |file, window, cx| {
                let _gone = this.update(cx, |composer, cx| composer.open_photo(file, window, cx));
            }
        });
        let remove: FileAction = Rc::new(move |file, window, cx| {
            let _gone = this.update(cx, |composer, cx| composer.remove(&file.id, window, cx));
        });
        let chips = (!files.is_empty()).then(|| {
            div()
                .id("draft-files")
                .named(Role::Group, "Attachments")
                .flex()
                .items_center()
                .gap(px(8.))
                .pt(px(6.))
                .px(px(6.))
                .pb(px(2.))
                .overflow_x_scroll()
                .children(files.iter().map(|file| {
                    draft_files::chip(file, t, &open, (!closed && !locked).then_some(&remove), cx)
                }))
        });
        let field = div()
            .flex_1()
            .min_w_0()
            .text_step(FIELD_TEXT)
            .line_height(px(FIELD_LINE_HEIGHT))
            .text_color(t.ink)
            .when(tall, |field| {
                field.w_full().pt(px(10.)).px(px(12.)).pb(px(4.))
            })
            .when(!tall, |field| field.px(px(8.)).py(px(12.)))
            .child(self.field.clone());
        let radius = if tall { t.r_lg } else { t.r_xl };
        let mut card_shadow = vec![card_ring(t)];
        card_shadow.extend(t.shadow_float.iter().cloned());
        let card = div()
            .id("composer")
            .debug_selector(|| "composer".to_owned())
            .capture_action(cx.listener(|composer, _: &Paste, _, cx| {
                if composer.paste(cx) {
                    cx.stop_propagation();
                }
            }))
            .flex()
            .p(px(CARD_PAD))
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "minibot-composer",
                "Composer",
            ))
            .rounded(radius)
            .shadow(card_shadow)
            .child(glass(t.surface.opacity(COMPOSER_GLASS), radius))
            .map(|card| {
                if tall {
                    card.flex_col()
                        .gap(px(2.))
                        .children(chips)
                        .child(field)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(CONTROL_GAP))
                                .child(attach)
                                .child(div().flex_1())
                                .children(stop)
                                .children(send),
                        )
                } else {
                    card.items_end()
                        .gap(px(CONTROL_GAP))
                        .child(attach)
                        .child(field)
                        .children(stop)
                        .children(send)
                }
            })
            .when(escape_stop::any_armed(cx), |row| {
                row.child(escape_stop::pointer_disarms())
            });
        let viewer = self.viewing.as_ref().map(|viewing| {
            let closer = cx.entity().downgrade();
            minicode_ui::viewer::viewer(
                &viewer::look(t),
                window,
                cx,
                viewing,
                &self.viewer_focus,
                move |window, cx| {
                    let _gone = closer.update(cx, |composer, cx| composer.close_photo(window, cx));
                },
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(waiting_message.map(|text| {
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(
                        crate::conversation::bubble(t)
                            .bg(t.user)
                            .text_color(t.user_ink)
                            .child(text),
                    )
                    .child(
                        div()
                            .text_step(PX_13)
                            .text_color(t.ink2)
                            .child("Waiting to send"),
                    )
            }))
            .children(alert)
            .children(
                model_failure.map(|failure| {
                    crate::model_pill::catalog_failure(self.live.clone(), failure, t)
                }),
            )
            .children(notices)
            .child(match (pill, fit) {
                (Some(pill), PillFit::Hang) => div()
                    .relative()
                    .flex()
                    .child(self.column.probe())
                    .child(card.flex_1().min_w_0())
                    .child(
                        div()
                            .absolute()
                            .right_full()
                            .bottom_0()
                            .pr(px(PILL_GAP))
                            .child(pill),
                    ),
                (pill, _) => div()
                    .relative()
                    .flex()
                    .flex_row_reverse()
                    .items_end()
                    .gap(px(PILL_GAP))
                    .child(self.column.probe())
                    .child(card.flex_1().min_w_0())
                    .children(pill),
            })
            .children(viewer)
    }
}

fn line_width(text: &str, color: gpui::Hsla, window: &Window) -> Pixels {
    if text.is_empty() {
        return Pixels::ZERO;
    }
    let run = gpui::TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_owned().into(), FIELD_TEXT.px(), &[run], None)
        .width
}

pub fn drop_target(composer: &Entity<Composer>, header: Pixels, cx: &App) -> gpui::Div {
    let view = composer.read(cx);
    let local = view.local_files(cx);
    let can_attach = composer.clone();
    let attach = composer.clone();
    minicode_ui::drop_light::Target::new(
        div().absolute().inset_0().top(header),
        &view.drop_light,
        view.takes_drop(cx),
    )
    .route(
        move |cx| can_attach.read(cx).takes_drop(cx),
        move |paths: &ExternalPaths, _| Payload::from_files(&draft_files::dropped(paths), local),
        move |paths, cx| {
            attach.update(cx, |composer, cx| {
                composer.add(draft_files::dropped(paths), cx)
            })
        },
    )
    .content(div())
}

#[cfg(test)]
mod tests;
