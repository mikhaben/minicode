use gpui::{AnyElement, Context, Hsla, IntoElement, ParentElement, Styled, div, prelude::*, px};
use minicode_app_client::rules::automation_status::{
    AutomationTone, BannerAction, automation_banner, banner_meta_line,
};
use minicode_app_client::rules::time::clock_times_in;
use minicode_connection::minicode_protocol::automations::Automation;
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_13, PX_14, PX_15, TypeScaled};
use minicode_ui::{Icon, LucideIcon};

use super::{CLOCK, RoutineLeave, Routines};
use crate::settings::cells::{Size, Tone, actions, button};
use crate::states::ring;

const PAD_X: f32 = 16.;
const PAD_Y: f32 = 14.;
const ICON: f32 = 17.;
const BODY_LINE: f32 = 1.5;
const TINT: f32 = 0.09;
const EDGE: f32 = 0.3;
const TITLE_WEIGHT: gpui::FontWeight = gpui::FontWeight(600.);

pub fn tone_ink(tone: AutomationTone, look: &MiniTokens) -> Hsla {
    match tone {
        AutomationTone::Error => look.attn,
        AutomationTone::Warning => look.tone2,
        AutomationTone::Live => look.accent,
        AutomationTone::Success => look.ok,
        AutomationTone::Neutral => look.ink3,
    }
}

fn frame(tone: AutomationTone, look: &MiniTokens) -> (Hsla, Hsla) {
    match tone {
        AutomationTone::Neutral => (look.surface, look.line),
        tone => {
            let ink = tone_ink(tone, look);
            (ink.opacity(TINT), ink.opacity(EDGE))
        }
    }
}

impl Routines {
    fn banner_press(
        &mut self,
        routine: &Automation,
        action: BannerAction,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let id = routine.definition.id.clone();
        match action {
            BannerAction::Resume => self.toggle(&id, true, cx),
            BannerAction::AskAgent => {
                let home = self.home().map(|home| home.session_id.clone());
                if let Some((session_id, text)) = home.zip(self.fix_text(&id)) {
                    self.leave_to(RoutineLeave::AskMini { session_id, text }, window, cx);
                }
            }
            BannerAction::OpenRun => {
                if let Some(session_id) = routine
                    .failure
                    .as_ref()
                    .and_then(|failure| failure.session_id.clone())
                {
                    self.leave_to(
                        RoutineLeave::OpenRun {
                            session_id,
                            message_id: None,
                        },
                        window,
                        cx,
                    );
                }
            }
            BannerAction::Fix | BannerAction::UnarchiveAndResume => {}
        }
    }

    fn banner_action(&self, action: BannerAction) -> Option<(String, LucideIcon)> {
        match action {
            BannerAction::Resume => Some((action.label().to_owned(), LucideIcon::Play)),
            BannerAction::AskAgent if self.can_leave() => Some((
                format!("Ask {} to fix", self.bot_name()),
                LucideIcon::Sparkles,
            )),
            BannerAction::OpenRun if self.can_leave() => {
                Some((action.label().to_owned(), LucideIcon::MessagesSquare))
            }
            BannerAction::AskAgent
            | BannerAction::OpenRun
            | BannerAction::Fix
            | BannerAction::UnarchiveAndResume => None,
        }
    }

    pub(super) fn banner(
        &self,
        routine: &Automation,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = self.now();
        let status = self.status_look(routine);
        let banner = automation_banner(routine, &status)?;
        let meta = banner.meta.map(|meta| banner_meta_line(meta, &now));
        let (fill, edge) = frame(banner.tone, look);
        let mark = tone_ink(banner.tone, look);
        let selector = format!("routine-banner-{}", status.row.id());
        let buttons: Vec<_> = banner
            .actions
            .iter()
            .filter_map(|action| Some((*action, self.banner_action(*action)?)))
            .map(|(action, (label, icon))| {
                let pressed = routine.clone();
                button(
                    format!("routine-banner-{}", label.to_lowercase().replace(' ', "-")),
                    label,
                    Some(icon),
                    (Tone::Quiet, Size::Small),
                    true,
                    look,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.banner_press(&pressed, action, window, cx)
                }))
            })
            .collect();
        Some(
            div()
                .id(gpui::SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .named(gpui::Role::Status, banner.title.clone())
                .flex()
                .flex_col()
                .gap_2()
                .px(px(PAD_X))
                .py(px(PAD_Y))
                .rounded(look.r_lg)
                .bg(fill)
                .shadow(vec![ring(edge, 1., false)])
                .text_step(PX_14.with_leading(BODY_LINE))
                .text_color(look.ink2)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(
                            if banner.alert {
                                LucideIcon::CircleAlert
                            } else {
                                LucideIcon::Pause
                            },
                            px(ICON),
                            mark,
                        ))
                        .child(
                            div()
                                .text_step(PX_15)
                                .font_weight(TITLE_WEIGHT)
                                .text_color(look.ink)
                                .child(banner.title),
                        )
                        .children(
                            meta.map(|meta| {
                                div().text_step(PX_13).text_color(look.ink3).child(meta)
                            }),
                        ),
                )
                .when(!banner.body.is_empty(), |card| {
                    card.child(clock_times_in(&banner.body, CLOCK, self.text.as_ref()))
                })
                .when(!buttons.is_empty(), |card| {
                    card.child(actions().pt_1().children(buttons))
                })
                .into_any_element(),
        )
    }
}
