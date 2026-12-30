use std::time::Instant;

use gpui::{AnyElement, Context, Focusable, Window};
use minicode_app_client::rules::labels::session_display_title;
use minicode_connection::minicode_protocol::sessions::{
    AgentModeSetting, HostSession, SessionSetAgentModeParams, SessionsSetAgentMode,
};
use minicode_display::session_title::NEW_SESSION_TITLE;
use minicode_theme::Theme;
use minicode_ui::icon::HugeIcon;
use minicode_ui::modal::ModalFocus;

use super::Composer;
use super::mode_pill::{ModeLook, ModePill};
use crate::composer_files::{PlusRow, plus_row};
use crate::confirm::{Confirm, confirm_dialog};
use minicode_app_core::problem::problem;

pub const OPERATOR_ROW: &str = "composer-plus-operator";
pub const OPERATOR_PILL: &str = "composer-operator-pill";
pub const OPERATOR_CONFIRM: &str = "operator-confirm";
pub const OPERATOR: &str = "Operator";
const OPERATOR_DETAIL: &str = "Every project and session on this machine";
const TURN_ON_TITLE: &str = "Turn on Operator?";
const TURN_OFF_TITLE: &str = "Turn off Operator?";
const TURN_ON: &str = "Turn on";
const TURN_OFF: &str = "Turn off";
const TURN_OFF_PILL: &str = "Turn off Operator";

#[derive(Default)]
pub(super) struct Operator {
    offered: bool,
    on: bool,
    title: String,
    session_id: Option<String>,
    change: Option<Change>,
}

impl Operator {
    pub(super) fn confirming(&self) -> bool {
        self.change.is_some()
    }
}

struct Change {
    on: bool,
    busy: bool,
    error: Option<String>,
    focus: ModalFocus,
    since: Instant,
}

pub fn operator_body(title: &str) -> String {
    format!(
        "{title} can then see every project and session on this machine, and read, start, message, stop and rename any of them."
    )
}

impl Composer {
    pub(super) fn follow_operator(&mut self, host: &HostSession) {
        let session = &host.session;
        let operator = &mut self.operator;
        operator.offered = session.parent_session_id.is_none() && session.inbox_ask.is_none();
        operator.on = host.agent_mode == Some(AgentModeSetting::Operator);
        operator.title = session_display_title(&session.title, &session.harness).to_owned();
        operator.session_id = Some(session.id.clone());
    }

    pub(super) fn follow_draft_operator(&mut self) {
        let operator = &mut self.operator;
        if operator.session_id.take().is_some() {
            operator.on = false;
        }
        operator.offered = self.inbox.is_none();
        operator.title = NEW_SESSION_TITLE.to_owned();
    }

    pub(super) fn restore_draft_operator(&mut self, on: bool) {
        if self.operator.session_id.is_none() {
            self.operator.on = on;
        }
    }

    pub(super) fn operator_offered(&self) -> bool {
        self.operator.offered
    }

    pub fn operator_on(&self) -> bool {
        self.operator.offered && self.operator.on
    }

    pub(super) fn turn_operator(&mut self, on: bool, cx: &mut Context<Self>) {
        if !self.operator.offered {
            return;
        }
        if on {
            self.set_change(true, false, None, true, cx);
        } else {
            self.change_operator(false, cx);
        }
    }

    fn set_change(
        &mut self,
        on: bool,
        busy: bool,
        error: Option<String>,
        focus_now: bool,
        cx: &mut Context<Self>,
    ) {
        let (focus, since) = match self.operator.change.take() {
            Some(change) => (change.focus, change.since),
            None => (ModalFocus::new(cx), Instant::now()),
        };
        if focus_now {
            let focus = focus.clone();
            self.soon(move |window, cx| focus.focus(window, cx), cx);
        }
        self.operator.change = Some(Change {
            on,
            busy,
            error,
            focus,
            since,
        });
        cx.notify();
    }

    fn change_operator(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(session_id) = self.operator.session_id.clone() else {
            self.operator.on = on;
            self.operator.change = None;
            cx.notify();
            return;
        };
        self.set_change(on, true, None, false, cx);
        let request = self.machine.request::<SessionsSetAgentMode>(
            SessionSetAgentModeParams {
                session_id,
                mode: if on {
                    AgentModeSetting::Operator
                } else {
                    AgentModeSetting::Orchestrate
                },
                app: None,
            },
            cx,
        );
        cx.spawn(async move |composer, cx| {
            let answer = request.await;
            let _gone = composer.update(cx, |composer, cx| match answer {
                Ok(receipt) => {
                    composer.operator.on = receipt.agent_mode == AgentModeSetting::Operator;
                    composer.operator.change = None;
                    cx.notify();
                }
                Err(error) => composer.set_change(on, false, Some(problem(error)), true, cx),
            });
        })
        .detach();
    }

    fn cancel_operator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.operator.change = None;
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn render_operator_confirm(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let change = self
            .operator
            .change
            .as_ref()
            .filter(|change| change.on || change.error.is_some())?;
        let confirm = Confirm {
            id: OPERATOR_CONFIRM,
            title: if change.on {
                TURN_ON_TITLE
            } else {
                TURN_OFF_TITLE
            }
            .into(),
            body: change
                .error
                .clone()
                .unwrap_or_else(|| operator_body(&self.operator.title))
                .into(),
            confirm_label: if change.on { TURN_ON } else { TURN_OFF }.into(),
            danger: false,
            busy: change.busy,
            confirm_focused: false,
            since: change.since,
        };
        let on = change.on;
        let (confirming, cancelling) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(confirm_dialog(
            &confirm,
            &change.focus,
            theme,
            Some(move |_: &mut Window, cx: &mut gpui::App| {
                let _gone = confirming.update(cx, |composer, cx| composer.change_operator(on, cx));
            }),
            move |window, cx| {
                let _gone =
                    cancelling.update(cx, |composer, cx| composer.cancel_operator(window, cx));
            },
        ))
    }

    pub(super) fn operator_plus_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.operator.offered {
            return None;
        }
        let on = self.operator.on;
        let composer = cx.entity().downgrade();
        Some(plus_row(
            PlusRow {
                id: OPERATOR_ROW,
                icon: HugeIcon::CursorMagicSelection,
                icon_ink: theme.link,
                label: OPERATOR,
                detail: OPERATOR_DETAIL,
                checked: on,
            },
            theme,
            move |_, cx| {
                let _gone = composer.update(cx, |composer, cx| {
                    composer.plus_open = false;
                    composer.turn_operator(!on, cx);
                });
            },
        ))
    }

    pub(super) fn render_operator_pill(&self, cx: &mut Context<Self>) -> Option<ModePill> {
        if !self.operator_on() {
            return None;
        }
        let composer = cx.entity().downgrade();
        Some(ModePill::new(
            OPERATOR_PILL,
            HugeIcon::CursorMagicSelection,
            OPERATOR,
            TURN_OFF_PILL,
            ModeLook::Link,
            move |_, cx| {
                let _gone = composer.update(cx, |composer, cx| composer.turn_operator(false, cx));
            },
        ))
    }
}
