use std::time::Instant;

use futures::channel::oneshot::{self, Receiver, Sender};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, Task,
    Window, div, prelude::*, px,
};
use minicode_app_client::rules::automation_status::{
    AutomationTone, Now, StatusFacts, automation_status_look,
};
use minicode_app_client::rules::automations::automation_trigger_label;
use minicode_app_client::rules::labels::session_display_title;
use minicode_app_client::rules::notes::UNTITLED;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::automations::{
    Automation, AutomationLink, AutomationLinkRelation, AutomationsLinks, AutomationsLinksParams,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{AUTOMATION_ICON, HugeIcon, Icon};
use minicode_ui::modal::ModalFocus;
use minicode_ui::type_scale::{PX_11_5, PX_13, TypeScaled};

use super::Workspace;
use super::session_menu::{Bulk, tell};
use crate::automations::{AutomationAction, now_ms};
use crate::confirm::{Confirm, confirm_dialog_with};
use crate::scope::Scope;

const LIST_TOP: f32 = 12.;
const ROW_MIN_HEIGHT: f32 = 44.;
const ROW_X: f32 = 12.;
const ROW_GAP: f32 = 10.;
const ICON: f32 = 15.;
const PAUSE: f32 = 13.;

struct ConfirmRow {
    id: String,
    name: String,
    meta: String,
    pause: Option<AutomationTone>,
    opens: bool,
}

pub struct AutomationConfirm {
    confirm: Confirm,
    rows: Vec<ConfirmRow>,
    focus: ModalFocus,
    answer: Option<Sender<usize>>,
}

pub struct Delivering {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub target: String,
    pub title: String,
    pub row: Option<Automation>,
}

fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn plural<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}

pub struct ConfirmWords {
    pub title: String,
    pub body: String,
}

pub fn confirm_words(
    bulk: Bulk,
    main: &[String],
    subs: usize,
    multi: bool,
    automations: &[Delivering],
) -> ConfirmWords {
    let archive = bulk == Bulk::Archive;
    let verb = if archive { "Archive" } else { "Delete" };
    let (title, base) = if multi {
        (
            format!("{verb} {} sessions?", main.len()),
            if archive {
                "They move out of the list. Turn on the Archived filter to find them again."
            } else {
                "Their conversations are removed for good. This can\u{2019}t be undone."
            }
            .to_owned(),
        )
    } else {
        let several = subs > 0;
        (
            format!(
                "{verb} this session{}?",
                if several {
                    format!(
                        " and its {subs} sub-session{}",
                        if subs == 1 { "" } else { "s" }
                    )
                } else {
                    String::new()
                }
            ),
            match (archive, several) {
                (true, true) => {
                    "They move out of the list. Turn on the Archived filter to find them again."
                }
                (true, false) => {
                    "It moves out of the list. Turn on the Archived filter to find it again."
                }
                (false, true) => {
                    "Their conversations are removed for good. This can\u{2019}t be undone."
                }
                (false, false) => {
                    "Its conversation is removed for good. This can\u{2019}t be undone."
                }
            }
            .to_owned(),
        )
    };
    let mut targets: Vec<String> = Vec::new();
    let mut target_ids: Vec<&str> = Vec::new();
    for row in automations {
        if !target_ids.contains(&row.target.as_str()) {
            target_ids.push(&row.target);
            targets.push(row.title.clone());
        }
    }
    let into = if multi {
        format!("into {}", and_list(&targets))
    } else if target_ids.len() == 1 && main.first().map(String::as_str) != Some(target_ids[0]) {
        format!("into {}, one of its sub-sessions", targets[0])
    } else {
        "into this session".to_owned()
    };
    let count = automations.len();
    let who = if count == 1 {
        "An automation delivers".to_owned()
    } else {
        format!("{count} automations deliver")
    };
    let active = automations.iter().filter(|row| row.enabled).count();
    let them = plural(active, "it", "them");
    let what = if active > 0 {
        let paused = if active == count {
            them.to_owned()
        } else if active == 1 {
            "the one still running".to_owned()
        } else {
            format!("the {active} still running")
        };
        format!(
            "{} pauses {paused} until {} a new place for runs{}.",
            if archive { "Archiving" } else { "Deleting" },
            plural(active, "it has", "they have"),
            if archive {
                format!("; restoring the session won\u{2019}t resume {them}")
            } else {
                String::new()
            }
        )
    } else {
        format!(
            "{} already paused.",
            plural(count, "It\u{2019}s", "They\u{2019}re")
        )
    };
    ConfirmWords {
        title,
        body: format!("{base}\n\n{who} runs {into}. {what}"),
    }
}

fn subtree_len(sessions: &[(String, Option<String>)], roots: &[String]) -> usize {
    let mut all = roots.to_vec();
    let mut index = 0;
    while index < all.len() {
        for (id, parent) in sessions {
            if parent.as_deref() == Some(all[index].as_str()) && !all.contains(id) {
                all.push(id.clone());
            }
        }
        index += 1;
    }
    all.len()
}

impl Workspace {
    fn links_on_this_machine(
        &self,
        ids: &[String],
        cx: &gpui::App,
    ) -> Task<Result<Vec<AutomationLink>, CommandError>> {
        let asks: Vec<_> = self
            .machine
            .iter()
            .flat_map(|machine| {
                ids.iter()
                    .filter(|id| Scope::of(id).env.is_none())
                    .map(|id| {
                        let params = AutomationsLinksParams {
                            session_id: id.clone(),
                            app: None,
                        };
                        machine.request::<AutomationsLinks>(params, cx)
                    })
            })
            .collect();
        cx.background_executor().spawn(async move {
            let mut links: Vec<AutomationLink> = Vec::new();
            for ask in asks {
                for link in ask.await? {
                    if link.relation == AutomationLinkRelation::Delivers
                        && !links
                            .iter()
                            .any(|seen| seen.automation_id == link.automation_id)
                    {
                        links.push(link);
                    }
                }
            }
            Ok(links)
        })
    }

    fn delivering(&self, links: Vec<AutomationLink>, cx: &gpui::App) -> Vec<Delivering> {
        let rows = self.automation_rows(cx);
        links
            .into_iter()
            .map(|link| {
                let row = rows
                    .iter()
                    .find(|row| row.definition.id == link.automation_id)
                    .cloned();
                let title = self
                    .summary_of(&link.session_id)
                    .map(|summary| {
                        session_display_title(&summary.title, &summary.harness).to_owned()
                    })
                    .or_else(|| {
                        row.as_ref()
                            .and_then(|row| row.target_session.as_ref())
                            .and_then(|target| target.title.clone())
                    })
                    .unwrap_or_else(|| UNTITLED.to_owned());
                Delivering {
                    id: link.automation_id,
                    name: link.name,
                    enabled: link.enabled,
                    target: link.session_id,
                    title,
                    row,
                }
            })
            .collect()
    }

    pub(super) fn after_delivering(
        &self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(
            &mut Self,
            Vec<String>,
            Vec<Delivering>,
            &mut Window,
            &mut Context<Self>,
        ) -> Task<bool>
        + 'static,
    ) -> Task<bool> {
        let links = self.links_on_this_machine(&ids, cx);
        cx.spawn_in(window, async move |workspace, cx| {
            let links = match links.await {
                Ok(links) => links,
                Err(error) => {
                    let _ = cx.update(|window, cx| {
                        tell(
                            format!(
                                "Could not check which automations deliver into this conversation.\n\n{error}"
                            ),
                            window,
                            cx,
                        )
                    });
                    return false;
                }
            };
            let Ok(asked) = workspace.update_in(cx, |workspace, window, cx| {
                let delivering = workspace.delivering(links, cx);
                then(workspace, ids, delivering, window, cx)
            }) else {
                return false;
            };
            asked.await
        })
    }

    pub(super) fn automation_confirm(
        &mut self,
        ids: &[String],
        automations: Vec<Delivering>,
        bulk: Bulk,
        multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Receiver<usize> {
        let sessions: Vec<(String, Option<String>)> = self
            .sessions
            .rows()
            .map(|row| (row.id.clone(), row.parent_session_id.clone()))
            .collect();
        let subs = subtree_len(&sessions, ids).saturating_sub(ids.len());
        let words = confirm_words(bulk, ids, subs, multi, &automations);
        let now = now_ms();
        let clock = self.clock.clone();
        let rows = automations
            .into_iter()
            .map(|delivering| {
                let pause = match &delivering.row {
                    Some(row) => {
                        automation_status_look(
                            &StatusFacts::of(row),
                            &Now {
                                at_ms: now,
                                clock: clock.format,
                                tz: &clock.tz,
                                text: clock.text.as_ref(),
                            },
                        )
                        .pause
                    }
                    None => (!delivering.enabled).then_some(AutomationTone::Neutral),
                };
                let trigger = delivering
                    .row
                    .as_ref()
                    .and_then(|row| row.definition.triggers.first())
                    .map(|trigger| {
                        automation_trigger_label(trigger, clock.format, clock.text.as_ref())
                    });
                let elsewhere = multi || ids.first() != Some(&delivering.target);
                let into = elsewhere.then(|| format!("into {}", delivering.title));
                ConfirmRow {
                    opens: delivering.row.is_some(),
                    id: delivering.id,
                    name: delivering.name,
                    meta: trigger
                        .into_iter()
                        .chain(into)
                        .collect::<Vec<_>>()
                        .join(" \u{b7} "),
                    pause,
                }
            })
            .collect();
        let (sender, receiver) = oneshot::channel();
        let focus = ModalFocus::new(cx);
        focus.focus(window, cx);
        self.automations_state.confirm = Some(AutomationConfirm {
            confirm: Confirm {
                id: "automation-confirm",
                title: words.title.into(),
                body: words.body.into(),
                confirm_label: match bulk {
                    Bulk::Archive => "Archive",
                    Bulk::Delete => "Delete",
                }
                .into(),
                danger: bulk == Bulk::Delete,
                busy: false,
                confirm_focused: true,
                since: Instant::now(),
            },
            rows,
            focus,
            answer: Some(sender),
        });
        cx.notify();
        receiver
    }

    fn answer_automation_confirm(&mut self, answer: usize, cx: &mut Context<Self>) {
        if let Some(mut confirm) = self.automations_state.confirm.take()
            && let Some(sender) = confirm.answer.take()
        {
            let _ = sender.send(answer);
        }
        cx.notify();
    }

    pub(super) fn automation_confirm_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirm = self.automations_state.confirm.as_ref()?;
        let theme = *minicode_ui::theme(cx);
        let rows = confirm
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let open = cx.entity().downgrade();
                let id = row.id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .min_h(px(ROW_MIN_HEIGHT))
                    .px(px(ROW_X))
                    .when(index > 0, |line| {
                        line.border_t_1().border_color(theme.stroke_control)
                    })
                    .child(Icon::new(AUTOMATION_ICON, px(ICON), theme.needs))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "automation-confirm-{}",
                                        row.id
                                    )))
                                    .truncate()
                                    .text_step(PX_13)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .when(row.opens, |name| {
                                        name.named(gpui::Role::Link, row.name.clone())
                                            .reachable(minicode_outline(&theme))
                                            .cursor_pointer()
                                            .hover(|style| style.underline())
                                            .on_click(move |_, window, cx| {
                                                let _ = open.update(cx, |workspace, cx| {
                                                    workspace.answer_automation_confirm(1, cx);
                                                    workspace.automation_action(
                                                        &AutomationAction::Open(id.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            })
                                    })
                                    .child(row.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_step(PX_11_5)
                                    .text_color(theme.text_faint)
                                    .child(row.meta.clone()),
                            ),
                    )
                    .children(row.pause.map(|tone| {
                        div()
                            .id("automation-confirm-paused")
                            .named(gpui::Role::Image, "Paused")
                            .child(Icon::new(
                                HugeIcon::Pause,
                                px(PAUSE),
                                crate::automations::tone_colour(tone, &theme),
                            ))
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let list = div()
            .mt(px(LIST_TOP))
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_color(theme.stroke_control)
            .children(rows)
            .into_any_element();
        let (yes, no) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(confirm_dialog_with(
            &confirm.confirm,
            vec![list],
            &confirm.focus,
            &theme,
            Some(move |_: &mut Window, cx: &mut gpui::App| {
                let _ = yes.update(cx, |workspace, cx| {
                    workspace.answer_automation_confirm(0, cx)
                });
            }),
            move |_, cx| {
                let _ = no.update(cx, |workspace, cx| {
                    workspace.answer_automation_confirm(1, cx)
                });
            },
        ))
    }
}

#[cfg(test)]
mod tests;
