use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled, Window,
    div, prelude::*, px,
};
use minicode_theme::MiniTokens;

use crate::app::glass;
use crate::live::{Live, Outcome, RequestOutcome};
use minibot_native::pressable::Pressable;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

const TITLE: &str = "Unconfirmed actions";
const OPEN_DRAFT: &str = "Open draft to confirm";
const MAY_HAVE_COMPLETED: &str = "This action may have completed. Retry to confirm.";
const RETRY_ACTION: &str = "Retry action";
const PAD_Y: f32 = 8.;
const PAD_X: f32 = 16.;
const ROW_GAP: f32 = 8.;
const META_TEXT: TextStep = PX_12;
const PILL_HEIGHT: f32 = 30.;
const PILL_PAD: f32 = 12.;
const PILL_TEXT: TextStep = PX_12;
const PILL_WEIGHT: f32 = 550.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Send,
    Resend,
    Request(String),
}

#[derive(Clone)]
pub struct Unconfirmed {
    pub live: Entity<Live>,
    pub environment: String,
    pub session_id: String,
    pub kind: Kind,
}

pub type Open = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub fn collect<'a>(
    lives: impl IntoIterator<Item = &'a Entity<Live>>,
    cx: &App,
) -> Vec<Unconfirmed> {
    let mut rows = Vec::new();
    for entity in lives {
        let live = entity.read(cx);
        let Some(session_id) = live.home_id() else {
            continue;
        };
        let environment = live.environment().unwrap_or_default();
        let row = |kind| Unconfirmed {
            live: entity.clone(),
            environment: environment.to_owned(),
            session_id: session_id.to_owned(),
            kind,
        };
        if live
            .sending
            .as_ref()
            .is_some_and(|sending| matches!(sending.outcome, Outcome::Uncertain { .. }))
        {
            rows.push(row(Kind::Send));
        }
        if live
            .retrying
            .as_ref()
            .is_some_and(|retrying| matches!(retrying.outcome, Outcome::Uncertain { .. }))
        {
            rows.push(row(Kind::Resend));
        }
        let mut keys: Vec<&String> = live
            .requests
            .iter()
            .filter(|(_, outcome)| matches!(outcome, RequestOutcome::Uncertain { .. }))
            .map(|(key, _)| key)
            .collect();
        keys.sort();
        rows.extend(keys.into_iter().map(|key| row(Kind::Request(key.clone()))));
    }
    rows
}

fn pill(t: &MiniTokens, id: SharedString, label: &'static str) -> gpui::Stateful<gpui::Div> {
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(gpui::Role::Button, label)
        .pressable(t)
        .h(px(PILL_HEIGHT))
        .px(px(PILL_PAD))
        .flex()
        .items_center()
        .rounded_full()
        .bg(t.sunk)
        .text_step(PILL_TEXT)
        .font_weight(FontWeight(PILL_WEIGHT))
        .text_color(t.ink2)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(label)
}

pub fn list(t: &MiniTokens, rows: Vec<Unconfirmed>, open: Open) -> Option<AnyElement> {
    if rows.is_empty() {
        return None;
    }
    Some(
        div()
            .id("unconfirmed-actions")
            .debug_selector(|| "unconfirmed-actions".to_owned())
            .relative()
            .py(px(PAD_Y))
            .px(px(PAD_X))
            .rounded(t.r)
            .shadow(t.glass_ring.clone())
            .occlude()
            .child(div().absolute().inset_0().child(glass(t.glass_pill, t.r)))
            .child(
                div()
                    .relative()
                    .child(div().font_weight(FontWeight::BOLD).child(TITLE))
                    .children(rows.into_iter().enumerate().map(|(index, row)| {
                        let meta = format!("{} · {}", row.environment, row.session_id);
                        let action = match &row.kind {
                            Kind::Send => {
                                let open = open.clone();
                                let session_id = row.session_id.clone();
                                pill(t, format!("unconfirmed-open-{index}").into(), OPEN_DRAFT)
                                    .on_click(move |_, window, cx| {
                                        open(session_id.clone(), window, cx)
                                    })
                                    .into_any_element()
                            }
                            Kind::Resend | Kind::Request(_) => {
                                let live = row.live.clone();
                                let kind = row.kind.clone();
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .child(MAY_HAVE_COMPLETED)
                                    .child(
                                        pill(
                                            t,
                                            format!("unconfirmed-retry-{index}").into(),
                                            RETRY_ACTION,
                                        )
                                        .on_click(
                                            move |_, _, cx| {
                                                live.update(cx, |live, cx| match &kind {
                                                    Kind::Request(key) => {
                                                        live.retry_request(key, cx)
                                                    }
                                                    _ => live.retry_resend(cx),
                                                })
                                            },
                                        ),
                                    )
                                    .into_any_element()
                            }
                        };
                        div()
                            .mt(px(ROW_GAP))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(ROW_GAP))
                            .child(div().text_color(t.ink3).text_step(META_TEXT).child(meta))
                            .child(action)
                    })),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext};

    use super::*;
    use crate::live::{RequestMethod, Sending};

    #[gpui::test]
    fn every_uncertain_send_and_command_across_conversations_is_listed(cx: &mut TestAppContext) {
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let handle = runtime.handle().clone();
        let profile = |home: &str| {
            serde_json::from_value(serde_json::json!({
                "name": "Mini", "shape": "round", "color": "green", "tone": "brief",
                "onboarded": true, "updatedAt": 1,
                "home": { "sessionId": home, "projectId": "home", "cwd": "/tmp/home" }
            }))
            .expect("a profile")
        };
        let home = cx.new(|cx| Live::new(None, &handle, cx));
        let side = cx.new(|cx| Live::new(None, &handle, cx));
        home.update(cx, |live, _| {
            live.profile = Some(profile("home-1"));
            live.retrying = Some(Sending {
                send_id: "s0".into(),
                text: "again".into(),
                outcome: Outcome::Uncertain {
                    command_id: "c0".into(),
                    method: minicode_app_client::rules::follow_up::FollowUpMethod::Send,
                },
            });
            live.sending = Some(Sending {
                send_id: "s1".into(),
                text: "hello".into(),
                outcome: Outcome::Uncertain {
                    command_id: "c1".into(),
                    method: minicode_app_client::rules::follow_up::FollowUpMethod::Send,
                },
            });
        });
        side.update(cx, |live, _| {
            live.profile = Some(profile("side-1"));
            live.requests.insert(
                "archive".into(),
                RequestOutcome::Uncertain {
                    command_id: "c2".into(),
                    method: RequestMethod::Archive,
                },
            );
            live.requests
                .insert("usage-limit".into(), RequestOutcome::Pending);
        });
        let rows = cx.update(|cx| collect([&home, &side], cx));
        let shown: Vec<(String, Kind)> = rows
            .into_iter()
            .map(|row| (row.session_id, row.kind))
            .collect();
        assert_eq!(
            shown,
            [
                ("home-1".to_owned(), Kind::Send),
                ("home-1".to_owned(), Kind::Resend),
                ("side-1".to_owned(), Kind::Request("archive".into())),
            ]
        );
    }
}
