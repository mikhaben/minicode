use gpui::{AnyElement, Context, IntoElement, SharedString, div, prelude::*, px};
use minicode_app_client::rules::automation_status::StatusLook;
use minicode_connection::minicode_protocol::automations::Automation;
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::controls::{Toggle, ToggleLook};
use minicode_ui::type_scale::{PX_13, PX_15, TypeScaled};
use minicode_ui::{Icon, LucideIcon};

use super::banner::tone_ink;
use super::{Routines, new_action};
use crate::settings::action;
use crate::settings::cells::{CELL_MIN_HEIGHT, cell, group, tile};

const NAME_WEIGHT: gpui::FontWeight = gpui::FontWeight(560.);
const PAUSE_ICON: f32 = 14.;

fn row_text(name: String, look: &StatusLook, t: &MiniTokens) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_step(PX_15)
                        .font_weight(NAME_WEIGHT)
                        .text_color(t.ink)
                        .child(name),
                )
                .children(look.pause.map(|tone| {
                    div()
                        .id("routine-row-paused")
                        .flex_none()
                        .named(gpui::Role::Image, "Paused")
                        .child(Icon::new(
                            LucideIcon::Pause,
                            px(PAUSE_ICON),
                            tone_ink(tone, t),
                        ))
                })),
        )
        .child(
            div()
                .truncate()
                .text_step(PX_13)
                .text_color(tone_ink(look.tone, t))
                .child(look.line.clone()),
        )
}

impl Routines {
    fn list_row(
        &self,
        routine: &Automation,
        t: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let id = routine.definition.id.clone();
        let opened = id.clone();
        let toggled = id.clone();
        let look = self.status_look(routine);
        let enabled = routine.definition.enabled;
        cell(SharedString::from(format!("routine-row-{id}")), t)
            .pl_0()
            .py_0()
            .child(
                action(format!("routine-{id}"), "", t)
                    .named(
                        gpui::Role::Button,
                        format!("Open {}", routine.definition.name),
                    )
                    .flex_1()
                    .min_w_0()
                    .gap_4()
                    .min_h(px(CELL_MIN_HEIGHT))
                    .pl_4()
                    .py_2()
                    .rounded(t.r)
                    .child(tile(LucideIcon::Clock, t))
                    .child(row_text(routine.definition.name.clone(), &look, t))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.open(Some(opened.clone()), cx)),
                    ),
            )
            .child(
                Toggle::new(
                    SharedString::from(format!("routine-enabled-{id}")),
                    routine.definition.name.clone(),
                    enabled,
                    ToggleLook::minibot(t),
                )
                .disabled(!enabled && look.broken)
                .on_change({
                    let entity = cx.entity();
                    move |enabled, _, cx| {
                        entity.update(cx, |this, cx| this.toggle(&toggled, enabled, cx))
                    }
                }),
            )
    }

    pub(super) fn list(&self, look: &MiniTokens, cx: &mut Context<Self>) -> AnyElement {
        let mut page = div().flex().flex_col().gap_4();
        if let Some(error) = &self.error {
            page = page.child(div().text_color(look.attn).child(error.clone()));
        }
        let note = |text: String| {
            crate::states::state_panel(
                look,
                crate::states::StatePanel {
                    mood: crate::states::Mood::Empty,
                    title: text,
                    detail: None,
                    badge: Some(LucideIcon::Clock),
                    action: None,
                    secondary: None,
                },
            )
        };
        let reading = || {
            crate::settings::ui::reading(
                "routines-reading",
                format!("Loading routines on {}", self.machine_name),
                look,
            )
        };
        let Some(profile) = &self.profile else {
            return page.child(reading()).into_any_element();
        };
        if profile.home.is_none() {
            return page
                .child(note(format!(
                    "Finish setting up {} on {} first",
                    profile.name, self.machine_name
                )))
                .into_any_element();
        }
        match self.shown() {
            None => page = page.child(reading()),
            Some(rows) if rows.is_empty() => page = page.child(note("No routines yet".to_owned())),
            Some(rows) => {
                let rows: Vec<_> = rows
                    .into_iter()
                    .map(|routine| self.list_row(routine, look, cx))
                    .collect();
                page = page.child(group(None, rows, look));
            }
        }
        page.when(!self.in_settings && self.agent.is_some(), |page| {
            page.child(new_action(cx.entity(), look))
        })
        .into_any_element()
    }
}
