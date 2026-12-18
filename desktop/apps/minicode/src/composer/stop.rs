use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    Anchor, AnyElement, App, Bounds, Context, DispatchPhase, Focusable, Hsla, IntoElement,
    MouseDownEvent, ParentElement, PathBuilder, Pixels, Role, Styled, Subscription, Task, Window,
    anchored, canvas, div, point, prelude::*, px,
};
use minicode_app_client::rules::escape_stop::{
    ESCAPE_STOP_WINDOW, EscapeStopDecision, EscapeStopTarget, escape_stop_decision,
};
use minicode_app_client::rules::pending_send::{
    NOT_SENT_NOTICE, countdown_left, held_send, refused_holds,
};
use minicode_app_client::rules::stop_all::{
    ComposerStopScope, StopRow, StopSession, composer_stop_scope, descendants_of, stop_all_message,
};
use minicode_connection::link::MachineStatus;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::agent::{
    AgentsWatching, AgentsWatchingParams, WatchedSession,
};
use minicode_connection::minicode_protocol::sessions::{
    Attachment, ContextUsage, HostSession, SendingMessage, SessionCancelParams,
    SessionUndoSendParams, SessionsCancel, SessionsUndoSend,
};
use minicode_theme::{RADIUS_DESKTOP, SHADOW_FLOAT, Theme};
use minicode_ui::draft_files::attachment_key;
use minicode_ui::focus::TracksButton;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::motion::{self, CubicBezier, Rate};
use minicode_ui::tooltip::tooltip;

use super::{ACTION_SIZE, Composer, ComposerEvent, append_composer_insert};
use crate::confirm::{Confirm, confirm_dialog};
use crate::session_notice::{Notice, NoticeAction};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_9, PX_11, TextStep, TypeScaled};

pub const STOP: &str = "Stop";
const STOP_TIP: &str = "Stop the running turn. Queued messages wait until you resume them";
const STOP_ARMED: &str = "Press Esc again to stop";
const STOP_HINT_GAP: f32 = 11.;
const STOP_ALL_ARMED: &str = "Press Esc again to review Stop all work";
pub const UNDO_SEND: &str = "Undo send";
pub const UNDO_SEND_HINT: &str = "Undo send (Esc)";
pub const UNDO_OFFLINE: &str = "Undo is unavailable while this machine is disconnected";
pub const STOP_ALL_TITLE: &str = "Stop all work?";
pub const STOP_ALL: &str = "Stop all";
const STOP_ICON: f32 = 15.;
const ARMED_TEXT: TextStep = PX_9;
const UNDO_ICON: f32 = 14.;
const COUNTDOWN_INSET: f32 = 1.;
const COUNTDOWN_STROKE: f32 = 1.5;
const COUNTDOWN_ARC_STEPS: usize = 8;
const OFF_OPACITY: f32 = 0.4;
const STOP_FLASH: Duration = Duration::from_millis(430);
const STOP_RIPPLE: Duration = Duration::from_millis(330);
const STOP_RIPPLE_REACH: f32 = 9.;

#[derive(Default)]
pub(super) struct SendState {
    session_id: Option<String>,
    run_id: Option<String>,
    own: HashSet<String>,
    sending: Vec<SendingMessage>,
    pub(super) harness: String,
    background_tasks: Vec<String>,
    background_agents: u32,
    watched: Vec<WatchedSession>,
    watch: Option<Task<()>>,
    armed: Option<(EscapeStopTarget, Instant)>,
    armed_wake: Option<Task<()>>,
    armed_keys: Option<Subscription>,
    stop_feedback: Option<Instant>,
    stop_all: Option<StopAllAsk>,
    pending_undo: bool,
}

struct StopAllAsk {
    stopping: bool,
    focus: minicode_ui::modal::ModalFocus,
    since: Instant,
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

type FollowedSend = (
    Option<String>,
    Vec<SendingMessage>,
    String,
    Vec<String>,
    u32,
    bool,
);

type Followed = (
    FollowedSend,
    Option<ContextUsage>,
    bool,
    Option<super::model::FollowedModel>,
    Option<(String, String, String, bool, bool)>,
    minicode_app_client::rules::SessionBadges,
);

pub(crate) fn stop_glyph(ink: gpui::Hsla) -> AnyElement {
    Icon::new(HugeIcon::Square, px(STOP_ICON), ink).into_any_element()
}

impl Composer {
    fn followed(&self) -> Followed {
        let state = &self.send_state;
        (
            (
                state.session_id.clone(),
                state.sending.clone(),
                state.harness.clone(),
                state.background_tasks.clone(),
                state.background_agents,
                state.stop_all.is_some(),
            ),
            self.context.usage.clone(),
            self.context.worktree_removed,
            self.followed_model(),
            self.followed_workspace(),
            self.badges.clone(),
        )
    }

    pub fn follow_session(&mut self, host: &HostSession, cx: &mut Context<Self>) {
        self.set_loading(false, cx);
        let before = self.followed();
        let state = &mut self.send_state;
        let session = &host.session;
        let changed = state.session_id.as_deref() != Some(session.id.as_str());
        state.session_id = Some(session.id.clone());
        state.run_id = host.run_id.clone();
        state.sending = session.sending.clone();
        state.harness = session.harness.to_string();
        state.background_tasks = session.background_tasks.clone();
        state.background_agents = session.background_agents;
        self.context.usage = session.context.clone();
        self.context.worktree_removed = session.worktree_removed;
        if changed {
            state.stop_feedback = None;
            state.watched.clear();
            self.watch_agents(session.id.clone(), cx);
        }
        if !self.stops_all() {
            self.send_state.stop_all = None;
        }
        self.follow_workspace(host, cx);
        self.follow_model(host, cx);
        self.follow_menus(host, cx);
        self.follow_badges(host);
        if self.held().is_some()
            && std::mem::take(&mut self.send_state.pending_undo)
            && self.machine_open(cx)
        {
            self.undo(cx);
        }
        if self.followed() != before {
            self.sync_unfocused_placeholder(cx);
            cx.notify();
        }
    }

    pub(super) fn send_state_session(&self) -> Option<String> {
        self.send_state.session_id.clone()
    }

    pub(super) fn sending_empty(&self) -> bool {
        self.send_state.sending.is_empty()
    }

    pub fn sent(&mut self, command_id: String, cx: &mut Context<Self>) {
        self.send_state.own.insert(command_id);
        self.sync_unfocused_placeholder(cx);
        cx.notify();
    }

    fn watch_agents(&mut self, session_id: String, cx: &mut Context<Self>) {
        let subscription = self.machine.subscribe::<AgentsWatching>(
            AgentsWatchingParams {
                session_id,
                app: None,
            },
            cx,
        );
        let Ok(mut subscription) = subscription else {
            self.send_state.watch = None;
            return;
        };
        self.send_state.watch = Some(cx.spawn(async move |composer, cx| {
            while let Some(step) = subscription.next().await {
                let gone = composer.update(cx, |composer, cx| {
                    if let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = step {
                        composer.send_state.watched = data.sessions;
                        if !composer.stops_all() {
                            composer.send_state.stop_all = None;
                        }
                        cx.notify();
                    }
                });
                if gone.is_err() {
                    break;
                }
            }
        }));
    }

    pub fn stop_scope(&self) -> ComposerStopScope {
        let state = &self.send_state;
        let Some(session_id) = state.session_id.as_deref() else {
            return ComposerStopScope::None;
        };
        let rows: Vec<StopRow> = state
            .watched
            .iter()
            .filter_map(|watched| {
                watched.row.as_ref().map(|row| StopRow {
                    id: watched.session_id.as_str(),
                    row,
                })
            })
            .collect();
        composer_stop_scope(
            StopSession {
                harness: &state.harness,
                background_tasks: &state.background_tasks,
                background_agents: state.background_agents,
                busy: self.busy,
            },
            &descendants_of(&rows, session_id),
        )
    }

    pub(super) fn stops_all(&self) -> bool {
        matches!(self.stop_scope(), ComposerStopScope::IdleAll(_))
    }

    pub(super) fn stop_all_open(&self) -> bool {
        self.send_state.stop_all.is_some()
    }

    pub(super) fn held(&self) -> Option<&SendingMessage> {
        held_send(&self.send_state.sending, &self.send_state.own)
    }

    fn machine_open(&self, cx: &gpui::App) -> bool {
        matches!(self.machine.status(cx), Some(MachineStatus::Open { .. }))
    }

    pub fn is_armed(&self, cx: &App) -> bool {
        self.armed_remaining(cx).is_some()
    }

    fn armed_remaining(&self, cx: &App) -> Option<Duration> {
        let (_, until) = self.send_state.armed.as_ref()?;
        let left = until.saturating_duration_since(cx.background_executor().now());
        (!left.is_zero()).then_some(left)
    }

    pub(super) fn stop_feedback(&self, cx: &App) -> Option<Duration> {
        let started = self.send_state.stop_feedback?;
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(started);
        (elapsed < STOP_FLASH).then_some(elapsed)
    }

    fn flash_stop(&mut self, now: Instant, cx: &mut Context<Self>) {
        self.send_state.stop_feedback = Some(now);
        cx.spawn(async move |composer, cx| {
            cx.background_executor().timer(STOP_FLASH).await;
            let _ = composer.update(cx, |composer, cx| {
                if composer.send_state.stop_feedback == Some(now) {
                    composer.send_state.stop_feedback = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub(super) fn hold_armed(&mut self) {
        if let Some((_, until)) = &mut self.send_state.armed {
            *until += Duration::from_secs(3600);
        }
        self.send_state.armed_wake = None;
    }

    fn disarm(&mut self) {
        self.send_state.armed = None;
        self.send_state.armed_wake = None;
        self.send_state.armed_keys = None;
    }

    pub(super) fn clear_pending_undo(&mut self) {
        self.send_state.pending_undo = false;
    }

    pub(super) fn overlay_blocks_escape(&self, cx: &gpui::App) -> bool {
        self.model_menu_open(cx)
            || self.access_menu_open(cx)
            || self.model_card_open(cx)
            || self.context.open
    }

    pub(crate) fn unclaimed_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewing.is_some() || self.plus_open || self.overlay_blocks_escape(cx) {
            return;
        }
        if self.menus_key("escape", window, cx) {
            return;
        }
        self.escape(window, cx);
    }

    pub(crate) fn disarm_escape_stop(&mut self, cx: &mut Context<Self>) {
        if self.send_state.armed.is_some() {
            self.disarm();
            cx.notify();
        }
    }

    fn disarm_on_other_keys(&mut self, window: &Window, cx: &mut Context<Self>) {
        let armed_in = window.window_handle();
        let composer = cx.weak_entity();
        self.send_state.armed_keys = Some(cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != armed_in || event.keystroke.key == "escape" {
                return;
            }
            let _ = composer.update(cx, |composer, cx| {
                composer.disarm();
                cx.notify();
            });
        }));
    }

    fn disarm_on_pointer_press(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let composer = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let composer = composer.clone();
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let _ = composer.update(cx, |composer, cx| {
                        composer.disarm();
                        cx.notify();
                    });
                });
            },
        )
        .absolute()
        .size_0()
    }

    pub fn request_stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.disarm();
        if self.busy || !self.stops_all() {
            cx.emit(ComposerEvent::Stop);
            cx.notify();
            return;
        }
        let focus = minicode_ui::modal::ModalFocus::new(cx);
        focus.focus(window, cx);
        self.send_state.stop_all = Some(StopAllAsk {
            stopping: false,
            focus,
            since: cx.background_executor().now(),
        });
        cx.notify();
    }

    fn cancel_stop_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_state.stop_all = None;
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    fn confirm_stop_all(&mut self, cx: &mut Context<Self>) {
        let (Some(ask), Some(session_id)) = (
            self.send_state.stop_all.as_mut(),
            self.send_state.session_id.clone(),
        ) else {
            return;
        };
        ask.stopping = true;
        let request = self.machine.request::<SessionsCancel>(
            SessionCancelParams {
                session_id,
                run_id: None,
                agents: Some(true),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |composer, cx| {
            let answer = request.await;
            let _ = composer.update(cx, |composer, cx| {
                composer.send_state.stop_all = None;
                if let Err(error) = answer {
                    composer.file_notice = Some(format!("Stopping failed: {error}"));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.held().is_some() {
            self.send_state.pending_undo = false;
            if self.machine_open(cx) {
                let focus = self.focus_handle(cx);
                window.focus(&focus, cx);
                self.undo(cx);
            }
            return true;
        }
        if self.awaiting_hold {
            if self.machine_open(cx) {
                let focus = self.focus_handle(cx);
                window.focus(&focus, cx);
                self.send_state.pending_undo = true;
            }
            return true;
        }
        if !self.busy && !self.stops_all() {
            return false;
        }
        let Some(session_id) = self.send_state.session_id.clone() else {
            return false;
        };
        let target = EscapeStopTarget {
            session_id,
            run_id: self.busy.then(|| self.send_state.run_id.clone()).flatten(),
        };
        let now = cx.background_executor().now();
        let armed = self
            .send_state
            .armed
            .as_ref()
            .map(|(armed, until)| (armed, *until));
        match escape_stop_decision(armed, &target, now) {
            EscapeStopDecision::Stop => {
                if self.busy {
                    self.flash_stop(now, cx);
                }
                self.request_stop(window, cx);
            }
            EscapeStopDecision::Arm => {
                self.send_state.stop_feedback = None;
                self.send_state.armed = Some((target, now + ESCAPE_STOP_WINDOW));
                self.disarm_on_other_keys(window, cx);
                self.send_state.armed_wake = Some(cx.spawn(async move |composer, cx| {
                    cx.background_executor().timer(ESCAPE_STOP_WINDOW).await;
                    let _ = composer.update(cx, |composer, cx| {
                        composer.disarm();
                        cx.notify();
                    });
                }));
                cx.notify();
            }
        }
        true
    }

    fn take_back(&mut self, message: SendingMessage, restore: bool, cx: &mut Context<Self>) {
        let Some(session_id) = self.send_state.session_id.clone() else {
            return;
        };
        if !self.delivery_taking_back(&message.id) {
            return;
        }
        self.send_state.pending_undo = false;
        self.file_notice = None;
        let request = self.machine.request::<SessionsUndoSend>(
            SessionUndoSendParams {
                session_id,
                message_id: message.id.clone(),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |composer, cx| {
            let answer = request.await;
            let _ = composer.update(cx, |composer, cx| {
                let already_sent = matches!(
                    &answer,
                    Err(minicode_connection::link::CommandError::Server(wire))
                        if wire.code == minicode_connection::minicode_protocol::ErrorCode::Conflict
                            && wire.reason.as_deref() == Some("already_sent")
                );
                let accepted = answer.is_ok();
                if accepted || already_sent {
                    composer.send_state.own.remove(&message.id);
                    composer
                        .send_state
                        .sending
                        .retain(|held| held.id != message.id);
                }
                match answer {
                    Ok(_) => {
                        if !composer.queued_send_taken_back(&message, restore, cx) && restore {
                            composer.restore(&message, cx);
                        }
                        cx.emit(ComposerEvent::TookBack(message.id.clone()));
                    }
                    Err(_) if already_sent => {}
                    Err(error) => composer.file_notice = Some(format!("Undo failed: {error}")),
                }
                composer.delivery_taken_back(&message.id, accepted || already_sent, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(message) = self.held().cloned() {
            self.take_back(message, true, cx);
        }
    }

    pub(super) fn keep_sent_photos(&mut self, prepared: &[(String, Attachment)], cx: &mut App) {
        let held: HashSet<String> = self
            .send_state
            .sending
            .iter()
            .flat_map(|message| &message.attachments)
            .filter_map(attachment_key)
            .collect();
        let drop_keys: Vec<String> = self
            .sent_photos
            .keys()
            .filter(|key| !held.contains(*key))
            .cloned()
            .collect();
        for key in drop_keys {
            if let Some(photo) = self.sent_photos.remove(&key) {
                photo.release_from_atlas(cx);
            }
        }
        for (id, attachment) in prepared {
            if let Some(photo) = self
                .files
                .iter()
                .find(|file| &file.id == id)
                .and_then(|file| file.photo.as_ref())
                && let Some(key) = attachment_key(attachment)
                && let Some(previous) = self.sent_photos.insert(key, photo.clone())
            {
                previous.release_from_atlas(cx);
            }
        }
    }

    pub(super) fn restore(&mut self, message: &SendingMessage, cx: &mut Context<Self>) {
        if self.restore_delivery(message, cx) {
            return;
        }
        let text = self.field.read(cx).text().to_owned();
        let next = if text.is_empty() {
            message.text.clone()
        } else {
            append_composer_insert(&text, &message.text)
        };
        self.set_text(&next, cx);
        let files = self.restored_attachment_refs(&message.attachments, &[]);
        self.add(files, cx);
        self.hydrate_recalled_photos(cx);
    }

    pub fn refused_notices(&self, cx: &mut Context<Self>) -> Vec<Notice> {
        let disabled = !self.machine_open(cx);
        refused_holds(&self.send_state.sending)
            .map(|hold| {
                let action = |label: &'static str, restore: bool| {
                    let (composer, hold) = (cx.entity().downgrade(), hold.clone());
                    NoticeAction {
                        label,
                        run: Rc::new(move |_, cx| {
                            let _ = composer.update(cx, |composer, cx| {
                                composer.take_back(hold.clone(), restore, cx)
                            });
                        }),
                    }
                };
                Notice {
                    text: NOT_SENT_NOTICE.to_owned(),
                    detail: hold.refused.as_ref().map(|refused| refused.message.clone()),
                    alert: true,
                    actions: vec![action("Edit", true), action("Remove", false)],
                    disabled,
                }
            })
            .collect()
    }

    pub(super) fn render_stop_all(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ask = self.send_state.stop_all.as_ref()?;
        let ComposerStopScope::IdleAll(work) = self.stop_scope() else {
            return None;
        };
        let can_stop = !work.agents.is_empty() || !work.commands.is_empty();
        let confirm = Confirm {
            id: "stop-all",
            title: STOP_ALL_TITLE.into(),
            body: stop_all_message(&work).into(),
            confirm_label: STOP_ALL.into(),
            danger: true,
            busy: ask.stopping,
            confirm_focused: true,
            since: ask.since,
        };
        let (confirming, cancelling) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(confirm_dialog(
            &confirm,
            &ask.focus,
            theme,
            can_stop.then_some(move |_: &mut Window, cx: &mut gpui::App| {
                let _ = confirming.update(cx, |composer, cx| composer.confirm_stop_all(cx));
            }),
            move |window, cx| {
                let _ = cancelling.update(cx, |composer, cx| composer.cancel_stop_all(window, cx));
            },
        ))
    }

    pub(super) fn render_stop(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_stop_sized(theme, ACTION_SIZE, window, cx)
    }

    pub(super) fn render_stop_sized(
        &self,
        theme: &Theme,
        size: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let remaining = self.armed_remaining(cx);
        let armed = remaining.is_some();
        let feedback = self.stop_feedback(cx);
        let confirming = feedback.is_some();
        let still = motion::still(cx).is_some();
        let ripple = feedback.filter(|elapsed| !still && *elapsed < STOP_RIPPLE);
        if !still && (armed || ripple.is_some()) {
            let _ = motion::request(Rate::Smooth, window, cx);
        }
        let focus = minicode_ui::focus::tab_stop("composer-stop", window, cx);
        let ring = focus
            .is_focus_visible(window)
            .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.pill, px(0.), theme.accent));
        let (fill, ink) = if confirming {
            (theme.failed, gpui::black())
        } else {
            (theme.accent, theme.on_accent)
        };
        let hint = if self.busy {
            STOP_ARMED
        } else {
            STOP_ALL_ARMED
        };
        let glyph = if armed {
            div()
                .debug_selector(|| "composer-stop-esc".into())
                .text_step(ARMED_TEXT)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .line_height(ARMED_TEXT.px())
                .text_color(ink)
                .child("esc")
                .into_any_element()
        } else {
            stop_glyph(ink)
        };
        let button = div()
            .id("composer-stop")
            .debug_selector(move || {
                if armed {
                    "composer-stop-armed".to_owned()
                } else if confirming {
                    "composer-stop-confirmed".to_owned()
                } else {
                    "composer-stop".to_owned()
                }
            })
            .flex()
            .flex_none()
            .relative()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded_full()
            .bg(fill)
            .child(glyph)
            .when_some(remaining, |button, remaining| {
                let left = if still {
                    1.
                } else {
                    remaining.as_secs_f32() / ESCAPE_STOP_WINDOW.as_secs_f32()
                };
                button
                    .child(self.disarm_on_pointer_press(cx))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .debug_selector(|| "composer-stop-countdown".into())
                            .child(
                                canvas(
                                    |_, _, _| {},
                                    move |bounds, _, window, _| {
                                        countdown(bounds, left, ink, window)
                                    },
                                )
                                .absolute()
                                .inset_0(),
                            ),
                    )
                    .child(stop_hint(theme, hint, self.busy, cx))
            })
            .when_some(ripple, |button, elapsed| {
                let t = elapsed.as_secs_f32() / STOP_RIPPLE.as_secs_f32();
                let spread = CubicBezier::new(0.15, 0.55, 0.3, 1.).at(t);
                button.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds: Bounds<Pixels>, _, window, _| {
                            let outset = COUNTDOWN_INSET + COUNTDOWN_STROKE / 2.;
                            let bounds = bounds.dilate(px(outset + STOP_RIPPLE_REACH * spread));
                            countdown(bounds, 1., fill.opacity(0.8 * (1. - spread)), window);
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            });
        if confirming {
            return button.into_any_element();
        }
        let hover = theme.accent_hover;
        button
            .hover(move |button| button.bg(hover))
            .cursor_pointer()
            .track_button(&focus)
            .children(ring)
            .named(Role::Button, if armed { hint } else { STOP })
            .when(!armed, |button| button.tooltip(tooltip(STOP_TIP)))
            .on_click(cx.listener(|composer, _, window, cx| composer.request_stop(window, cx)))
            .into_any_element()
    }

    pub(super) fn render_undo(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let held = self.held()?;
        let disabled = !self.machine_open(cx);
        let still = minicode_ui::motion::still(cx).is_some();
        let left = ring_left(held.until, still);
        if left > 0. && !still {
            let _ = minicode_ui::motion::request(minicode_ui::motion::Rate::Smooth, window, cx);
        }
        let (fill, ink) = (theme.accent, theme.on_accent);
        let ring = self
            .undo_focus
            .is_focus_visible(window)
            .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.pill, px(0.), theme.accent));
        Some(
            div()
                .id("composer-undo")
                .debug_selector(|| "composer-undo".to_owned())
                .track_button(&self.undo_focus)
                .when(!disabled, |button| button.cursor_pointer())
                .children(ring)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(ACTION_SIZE))
                .rounded_full()
                .bg(fill)
                .when(disabled, |button| button.opacity(OFF_OPACITY))
                .named(Role::Button, UNDO_SEND)
                .tooltip(tooltip(if disabled {
                    UNDO_OFFLINE
                } else {
                    UNDO_SEND_HINT
                }))
                .on_click(cx.listener(move |composer, _, window, cx| {
                    if !disabled {
                        let focus = composer.focus_handle(cx);
                        window.focus(&focus, cx);
                        composer.undo(cx);
                    }
                }))
                .child(Icon::new(HugeIcon::Undo2, px(UNDO_ICON), ink))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| countdown(bounds, left, ink, window),
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element(),
        )
    }
}

fn stop_hint(theme: &Theme, text: &'static str, busy: bool, cx: &App) -> impl IntoElement {
    let bubble = div()
        .id("composer-stop-hint")
        .debug_selector(|| "composer-stop-hint".into())
        .named(Role::Tooltip, text)
        .whitespace_nowrap()
        .flex()
        .items_center()
        .gap(px(4.))
        .shadow(vec![SHADOW_FLOAT])
        .pl(px(10.))
        .pr(px(10.))
        .py(px(4.))
        .text_step(PX_11)
        .text_color(theme.text);
    let hint = gpui::deferred(
        anchored()
            .anchor(Anchor::BottomRight)
            .offset(point(px(0.), px(-STOP_HINT_GAP)))
            .snap_to_window_with_margin(minicode_ui::popover::DEFAULT_VIEWPORT_MARGIN)
            .child(
                super::workspace::bubble_glass(bubble, theme, cx)
                    .child("Press")
                    .child(
                        div()
                            .relative()
                            .px(px(4.))
                            .rounded(RADIUS_DESKTOP.pill)
                            .border_1()
                            .border_color(theme.stroke_control)
                            .bg(theme.fill_control)
                            .child("Esc"),
                    )
                    .child(if busy {
                        "again to stop"
                    } else {
                        "again to review Stop all work"
                    }),
            ),
    );
    div().absolute().top_0().right_0().size_0().child(hint)
}

pub fn ring_left(until_ms: i64, still: bool) -> f32 {
    if still {
        1.
    } else {
        countdown_left(until_ms, unix_ms())
    }
}

fn countdown(bounds: Bounds<Pixels>, left: f32, ink: Hsla, window: &mut Window) {
    if left <= 0. {
        return;
    }
    let inset = COUNTDOWN_INSET + COUNTDOWN_STROKE / 2.;
    let (x0, y0) = (
        f32::from(bounds.origin.x) + inset,
        f32::from(bounds.origin.y) + inset,
    );
    let (w, h) = (
        f32::from(bounds.size.width) - 2. * inset,
        f32::from(bounds.size.height) - 2. * inset,
    );
    let points = rounded_rect_outline(x0, y0, w, h, w.min(h) / 2.);
    let left_arc = countdown_arc(&points, left);
    let Some(((x, y), rest)) = left_arc.split_first() else {
        return;
    };
    let mut path = PathBuilder::stroke(px(COUNTDOWN_STROKE));
    path.move_to(point(px(*x), px(*y)));
    for (x, y) in rest {
        path.line_to(point(px(*x), px(*y)));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

fn countdown_arc(outline: &[(f32, f32)], left: f32) -> Vec<(f32, f32)> {
    let lengths: Vec<f32> = outline
        .windows(2)
        .map(|pair| ((pair[1].0 - pair[0].0).powi(2) + (pair[1].1 - pair[0].1).powi(2)).sqrt())
        .collect();
    let mut elapsed = lengths.iter().sum::<f32>() * (1. - left.clamp(0., 1.));
    let mut arc = Vec::new();
    for (pair, length) in outline.windows(2).zip(lengths) {
        if elapsed >= length {
            elapsed -= length;
            continue;
        }
        if arc.is_empty() {
            let part = elapsed / length;
            arc.push((
                pair[0].0 + (pair[1].0 - pair[0].0) * part,
                pair[0].1 + (pair[1].1 - pair[0].1) * part,
            ));
            elapsed = 0.;
        }
        arc.push(pair[1]);
    }
    arc
}

fn rounded_rect_outline(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<(f32, f32)> {
    let corners = [
        (x + w - r, y + r, -std::f32::consts::FRAC_PI_2),
        (x + w - r, y + h - r, 0.),
        (x + r, y + h - r, std::f32::consts::FRAC_PI_2),
        (x + r, y + r, std::f32::consts::PI),
    ];
    let mut points = vec![(x + r, y)];
    for (cx, cy, start) in corners {
        for step in 0..=COUNTDOWN_ARC_STEPS {
            let angle =
                start + std::f32::consts::FRAC_PI_2 * step as f32 / COUNTDOWN_ARC_STEPS as f32;
            points.push((cx + r * angle.cos(), cy + r * angle.sin()));
        }
    }
    points.push((x + r, y));
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_undo_ring_drains_clockwise_and_always_ends_at_the_top() {
        let outline = rounded_rect_outline(0., 0., 24., 24., 12.);
        let full = countdown_arc(&outline, 1.);
        assert_eq!(full.first(), outline.first());
        assert_eq!(full.last(), outline.last());
        let quarter_gone = countdown_arc(&outline, 0.75);
        let start = quarter_gone[0];
        assert!(
            (start.0 - 24.).abs() < 0.5 && (start.1 - 12.).abs() < 0.5,
            "a quarter elapsed clears the arc from twelve to three o'clock: {start:?}"
        );
        assert_eq!(quarter_gone.last(), outline.last());
        assert!(countdown_arc(&outline, 0.).len() <= 1);
    }

    #[test]
    fn the_countdown_outline_starts_top_left_and_runs_clockwise_back_to_its_start() {
        let points = rounded_rect_outline(0., 0., 24., 24., 5.);
        assert_eq!(points.first(), Some(&(5., 0.)));
        assert_eq!(points.last(), Some(&(5., 0.)));
        let right = points
            .iter()
            .position(|(x, _)| (*x - 24.).abs() < 0.01)
            .expect("the right edge");
        let bottom = points
            .iter()
            .position(|(_, y)| (*y - 24.).abs() < 0.01)
            .expect("the bottom edge");
        assert!(
            right < bottom,
            "clockwise: the right edge comes before the bottom"
        );
    }
}
