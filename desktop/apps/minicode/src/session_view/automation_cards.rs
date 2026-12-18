use gpui::{AnyElement, Context, FontWeight, SharedString, WeakEntity, div, prelude::*, px};
use minicode_app_client::rules::time::{clock_times_in, format_day_time};
use minicode_connection::minicode_protocol::automations::{Automation, AutomationPauseCause};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_12_5, PX_14, TypeScaled};
use minicode_ui::{Button, ButtonSize, IconButton};

use super::{SessionEvent, SessionView};
use crate::automations::AutomationAction;
use crate::automations::{ASK_AGENT_TO_FIX, FIX, OPEN_RUN, UNARCHIVE_AND_RESUME};

pub const DISMISS: &str = "Dismiss";
pub const PAUSE: &str = "Pause";
pub const RESUME: &str = "Resume";
const CARD_GAP: f32 = 6.;
const CARD_X: f32 = 14.;
const CARD_Y: f32 = 12.;
const CARDS_GAP: f32 = 6.;
const CARDS_BELOW: f32 = 8.;
const HEAD_GAP: f32 = 9.;
const HEAD_RIGHT: f32 = 28.;
const HEAD_ICON: f32 = 16.;
const CLOSE_INSET: f32 = 8.;
const CLOSE_ICON: f32 = 14.;
const ACTIONS_TOP: f32 = 4.;
const ACTIONS_GAP: f32 = 8.;
const LINK_GAP: f32 = 4.;
const LINE: f32 = 1.55;
const RESULT_PREFIX: &str = "The run finished, but its result couldn\u{2019}t be added to ";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardHead {
    Failed(String),
    NotArrived(String),
    Paused(String),
    SeveralPaused(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureCard {
    pub id: String,
    pub head: CardHead,
    pub at: i64,
    pub undelivered: bool,
    pub reason: String,
    pub run_id: String,
    pub run_session: Option<String>,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LostCard {
    pub head: CardHead,
    pub automations: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionCards {
    None,
    Failures(Vec<FailureCard>),
    Lost(LostCard),
}

fn delivering(rows: &[Automation], session_id: &str) -> Vec<Automation> {
    rows.iter()
        .filter(|row| row.definition.target_session_id.as_deref() == Some(session_id))
        .cloned()
        .collect()
}

pub fn session_cards(rows: &[Automation], session_id: &str, archived: bool) -> SessionCards {
    let mine = delivering(rows, session_id);
    if archived {
        let paused: Vec<(String, String)> = mine
            .iter()
            .filter(|row| {
                !row.definition.enabled && row.pause_cause == Some(AutomationPauseCause::TargetLost)
            })
            .map(|row| (row.definition.id.clone(), row.definition.name.clone()))
            .collect();
        return match paused.as_slice() {
            [] => SessionCards::None,
            [(_, name)] => SessionCards::Lost(LostCard {
                head: CardHead::Paused(name.clone()),
                automations: paused,
            }),
            several => SessionCards::Lost(LostCard {
                head: CardHead::SeveralPaused(several.len()),
                automations: paused,
            }),
        };
    }
    let failures: Vec<FailureCard> = mine
        .iter()
        .filter_map(|row| {
            let failure = row.failure.as_ref()?;
            let name = row.definition.name.clone();
            Some(FailureCard {
                id: row.definition.id.clone(),
                head: if failure.undelivered {
                    CardHead::NotArrived(name)
                } else {
                    CardHead::Failed(name)
                },
                at: failure.at,
                undelivered: failure.undelivered,
                reason: failure.reason.clone(),
                run_id: failure.run_id.clone(),
                run_session: failure.session_id.clone(),
                enabled: row.definition.enabled,
            })
        })
        .collect();
    if failures.is_empty() {
        SessionCards::None
    } else {
        SessionCards::Failures(failures)
    }
}

pub fn failure_body(card: &FailureCard, when: &str) -> String {
    let reason = card
        .reason
        .strip_prefix(RESULT_PREFIX)
        .and_then(|rest| rest.split_once(": ").map(|(_, why)| why))
        .unwrap_or(&card.reason);
    format!(
        "Its run {when} {}. {reason} The agent here didn\u{2019}t see it.",
        if card.undelivered {
            "finished, but its result couldn\u{2019}t be added here"
        } else {
            "failed"
        }
    )
}

pub fn lost_body(names: &[String]) -> String {
    match names {
        [_] => "It delivers its runs into this session, which is archived. Unarchiving alone won\u{2019}t resume it.".to_owned(),
        _ => "deliver their runs into this session, which is archived. Unarchiving alone won\u{2019}t resume them.".to_owned(),
    }
}

fn card_shell(selector: String, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .named(gpui::Role::Status, "Automation")
        .relative()
        .flex()
        .flex_col()
        .gap(px(CARD_GAP))
        .px(px(CARD_X))
        .py(px(CARD_Y))
        .rounded(RADIUS_DESKTOP.lg)
        .bg(theme.needs_tint)
        .border_1()
        .border_color(theme.needs_line)
        .text_step(PX_14)
        .line_height(gpui::relative(LINE))
        .text_color(theme.text_secondary)
}

fn link(
    id: String,
    label: String,
    theme: &Theme,
    on_click: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let ink = theme.text;
    div()
        .id(SharedString::from(id))
        .named(gpui::Role::Link, label.clone())
        .reachable(minicode_outline(theme))
        .cursor_pointer()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink)
        .underline()
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx)
        })
        .child(label)
        .into_any_element()
}

fn and_joined(mut parts: Vec<AnyElement>) -> Vec<AnyElement> {
    let count = parts.len();
    let mut out = Vec::with_capacity(count * 2);
    for (index, part) in parts.drain(..).enumerate() {
        if index > 0 {
            out.push(
                div()
                    .child(if index + 1 == count { " and " } else { ", " })
                    .into_any_element(),
            );
        }
        out.push(part);
    }
    out
}

type View = WeakEntity<SessionView>;

fn emit(weak: &View, action: AutomationAction, cx: &mut gpui::App) {
    let _gone = weak.update(cx, |_, cx| cx.emit(SessionEvent::Automation(action)));
}

fn name_link(weak: &View, id: &str, name: &str, theme: &Theme) -> AnyElement {
    let weak = weak.clone();
    let target = id.to_owned();
    link(
        format!("automation-card-open-{id}"),
        name.to_owned(),
        theme,
        move |_, cx| emit(&weak, AutomationAction::Open(target.clone()), cx),
    )
}

fn action_button(
    weak: &View,
    id: String,
    label: &'static str,
    icon: HugeIcon,
    action: AutomationAction,
) -> Button {
    let weak = weak.clone();
    Button::secondary(SharedString::from(id), label)
        .size(ButtonSize::Compact)
        .icon(icon)
        .on_click(move |_, _, cx| emit(&weak, action.clone(), cx))
}

impl SessionView {
    fn automation_rows(&self, cx: &gpui::App) -> Vec<Automation> {
        self.automations
            .leases
            .read(cx)
            .state(&self.machine.id, "")
            .value()
            .cloned()
            .unwrap_or_default()
    }

    fn failure_card(&self, card: &FailureCard, weak: &View, theme: &Theme) -> AnyElement {
        let clock = &self.clock;
        let when = crate::automations::spoken_time(
            &format_day_time(
                card.at,
                crate::automations::now_ms(),
                clock.format,
                &clock.tz,
                clock.text.as_ref(),
            ),
            true,
        );
        let name = match &card.head {
            CardHead::Failed(name) | CardHead::NotArrived(name) => name.clone(),
            _ => String::new(),
        };
        let head = match &card.head {
            CardHead::NotArrived(_) => vec![
                div().child("The result of").into_any_element(),
                name_link(weak, &card.id, &name, theme),
                div().child("didn\u{2019}t arrive").into_any_element(),
            ],
            _ => vec![
                name_link(weak, &card.id, &name, theme),
                div().child("failed").into_any_element(),
            ],
        };
        let open = card.run_session.clone().map(|session_id| {
            let weak = weak.clone();
            div().child(link(
                format!("automation-card-run-{}", card.id),
                OPEN_RUN.to_owned(),
                theme,
                move |_, cx| {
                    emit(
                        &weak,
                        AutomationAction::OpenRun {
                            session_id: session_id.clone(),
                            message_id: None,
                        },
                        cx,
                    )
                },
            ))
        });
        let dismiss = {
            let weak = weak.clone();
            let action = AutomationAction::Dismiss {
                id: card.id.clone(),
                run_id: card.run_id.clone(),
            };
            div()
                .absolute()
                .top(px(CLOSE_INSET))
                .right(px(CLOSE_INSET))
                .child(
                    IconButton::new(
                        SharedString::from(format!("automation-card-dismiss-{}", card.id)),
                        HugeIcon::X,
                        px(CLOSE_ICON),
                        DISMISS,
                    )
                    .on_click(move |_, _, cx| emit(&weak, action.clone(), cx)),
                )
        };
        let tone = if card.undelivered {
            theme.needs
        } else {
            theme.failed
        };
        card_shell(format!("automation-card-{}", card.id), theme)
            .child(dismiss)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(HEAD_GAP))
                    .pr(px(HEAD_RIGHT))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(Icon::new(HugeIcon::AlertCircle, px(HEAD_ICON), tone))
                    .children(head),
            )
            .child(div().child(clock_times_in(
                &failure_body(card, &when),
                clock.format,
                clock.text.as_ref(),
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(ACTIONS_GAP))
                    .mt(px(ACTIONS_TOP))
                    .child(div().children(open))
                    .child(
                        div()
                            .flex()
                            .gap(px(ACTIONS_GAP))
                            .child(action_button(
                                weak,
                                format!("automation-card-pause-{}", card.id),
                                if card.enabled { PAUSE } else { RESUME },
                                if card.enabled {
                                    HugeIcon::Pause
                                } else {
                                    HugeIcon::Play
                                },
                                AutomationAction::SetEnabled {
                                    id: card.id.clone(),
                                    enabled: !card.enabled,
                                },
                            ))
                            .child(action_button(
                                weak,
                                format!("automation-card-fix-{}", card.id),
                                FIX,
                                HugeIcon::Wrench,
                                AutomationAction::Fix(vec![card.id.clone()]),
                            )),
                    ),
            )
            .into_any_element()
    }
}

fn lost_card(card: &LostCard, session_id: &str, weak: &View, theme: &Theme) -> AnyElement {
    let names: Vec<String> = card
        .automations
        .iter()
        .map(|(_, name)| name.clone())
        .collect();
    let head = match &card.head {
        CardHead::Paused(_) => {
            let (id, name) = &card.automations[0];
            vec![
                name_link(weak, id, name, theme),
                div().child("is paused").into_any_element(),
            ]
        }
        CardHead::SeveralPaused(count) => {
            vec![
                div()
                    .child(format!("{count} automations are paused"))
                    .into_any_element(),
            ]
        }
        _ => Vec::new(),
    };
    let body = if names.len() == 1 {
        vec![div().child(lost_body(&names)).into_any_element()]
    } else {
        let mut parts = and_joined(
            card.automations
                .iter()
                .map(|(id, name)| name_link(weak, id, name, theme))
                .collect(),
        );
        parts.push(
            div()
                .ml(px(LINK_GAP))
                .child(lost_body(&names))
                .into_any_element(),
        );
        parts
    };
    let ids = card.automations.iter().map(|(id, _)| id.clone()).collect();
    card_shell("automation-card-archived".to_owned(), theme)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(HEAD_GAP))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(Icon::new(HugeIcon::Pause, px(HEAD_ICON), theme.needs))
                .children(head),
        )
        .child(div().flex().flex_wrap().children(body))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(ACTIONS_GAP))
                .mt(px(ACTIONS_TOP))
                .child(action_button(
                    weak,
                    "automation-card-ask-agent".to_owned(),
                    ASK_AGENT_TO_FIX,
                    HugeIcon::Bot,
                    AutomationAction::Fix(ids),
                ))
                .child(action_button(
                    weak,
                    "automation-card-unarchive".to_owned(),
                    UNARCHIVE_AND_RESUME,
                    HugeIcon::Archive,
                    AutomationAction::UnarchiveAndResume {
                        session_id: session_id.to_owned(),
                    },
                )),
        )
        .into_any_element()
}

impl SessionView {
    pub fn linked_automations(&self, cx: &gpui::App) -> Vec<Automation> {
        let Some(host) = self.live.value() else {
            return Vec::new();
        };
        let session_id = crate::scope::unscoped(&self.row_id).1;
        let started = host.session.automation_id.as_deref();
        self.automation_rows(cx)
            .into_iter()
            .filter(|row| {
                let mine = Some(session_id.as_str());
                row.definition.target_session_id.as_deref() == mine
                    || row.definition.creator_session_id.as_deref() == mine
                    || started == Some(row.definition.id.as_str())
            })
            .collect()
    }

    pub(super) fn automation_cards(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let weak = cx.weak_entity();
        let host = self.live.value()?;
        let session_id = crate::scope::unscoped(&self.row_id).1;
        let rows = self.automation_rows(cx);
        let cards: Vec<AnyElement> = match session_cards(&rows, &session_id, host.archived) {
            SessionCards::None => return None,
            SessionCards::Failures(cards) => cards
                .iter()
                .map(|card| self.failure_card(card, &weak, theme))
                .collect(),
            SessionCards::Lost(card) => vec![lost_card(&card, &session_id, &weak, theme)],
        };
        Some(
            div()
                .debug_selector(|| "automation-cards".to_owned())
                .flex()
                .flex_col()
                .gap(px(CARDS_GAP))
                .pb(px(CARDS_BELOW))
                .text_step(PX_12_5)
                .children(cards)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;
