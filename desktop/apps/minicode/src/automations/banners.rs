use gpui::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, ParentElement, Role, SharedString, Styled,
    div, prelude::*, px,
};
pub use minicode_app_client::rules::automation_status::{
    ASK_AGENT_TO_FIX, FIX, OPEN_RUN, UNARCHIVE_AND_RESUME,
};
use minicode_app_client::rules::automation_status::{
    AutomationTone, BannerAction, BannerIcon, StateBannerAction, StatusFacts, StatusRow,
    automation_state_banner, automation_status_look, state_banner_meta_line,
};
use minicode_app_client::rules::time::clock_times_in;
pub use minicode_app_client::rules::time::spoken_time;
use minicode_connection::minicode_protocol::automations::{Automation, AutomationRunStatus};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};
use minicode_ui::{Button, ButtonSize};

use super::history::STOP_RUN;
use super::{AutomationAction, AutomationsView};

const MIN_HEIGHT: f32 = 48.;
const TEXT_MIN_WIDTH: f32 = 220.;
const COL_GAP: f32 = 24.;
const ROW_GAP: f32 = 8.;
const BODY_GAP: f32 = 2.;
const HEAD_GAP: f32 = 8.;
const PAD_LEFT: f32 = 16.;
const PAD_RIGHT: f32 = 12.;
const PAD_Y: f32 = 10.;
const ICON: f32 = 14.;
const DOT: f32 = 8.;
const DOT_X: f32 = 3.;
const BODY_INDENT: f32 = ICON + HEAD_GAP;
const LINE: f32 = 1.45;
const LIVE_TINT: f32 = 0.1;

pub fn tone_colour(tone: AutomationTone, theme: &Theme) -> Hsla {
    match tone {
        AutomationTone::Error => theme.failed,
        AutomationTone::Warning => theme.needs,
        AutomationTone::Live => theme.working,
        AutomationTone::Success => theme.done,
        AutomationTone::Neutral => theme.text_faint,
    }
}

pub fn banner_action_label(action: BannerAction) -> (&'static str, HugeIcon) {
    let icon = match action {
        BannerAction::UnarchiveAndResume => HugeIcon::Archive,
        BannerAction::Fix => HugeIcon::Wrench,
        BannerAction::AskAgent => HugeIcon::Bot,
        BannerAction::OpenRun => HugeIcon::CornerDownRight,
        BannerAction::Resume => HugeIcon::Play,
    };
    (action.label(), icon)
}

fn state_action_label(action: &StateBannerAction) -> (&'static str, HugeIcon) {
    match action {
        StateBannerAction::Banner(action) => banner_action_label(*action),
        StateBannerAction::OpenRun(_) => (OPEN_RUN, HugeIcon::CornerDownRight),
        StateBannerAction::StopRun(_) => (STOP_RUN, HugeIcon::Square),
    }
}

fn leading_mark(icon: BannerIcon, tone: AutomationTone, theme: &Theme) -> AnyElement {
    let color = match tone {
        AutomationTone::Error => theme.failed,
        AutomationTone::Warning => theme.needs,
        AutomationTone::Live => theme.working,
        AutomationTone::Success => theme.done,
        AutomationTone::Neutral => theme.text_tertiary,
    };
    match icon {
        BannerIcon::Pulse => div()
            .flex_none()
            .mx(px(DOT_X))
            .size(px(DOT))
            .rounded_full()
            .bg(color)
            .into_any_element(),
        BannerIcon::Alert => Icon::new(HugeIcon::AlertCircle, px(ICON), color).into_any_element(),
        BannerIcon::Pause => Icon::new(HugeIcon::Pause, px(ICON), color).into_any_element(),
        BannerIcon::Check => Icon::new(HugeIcon::Check, px(ICON), color).into_any_element(),
        BannerIcon::Stop => Icon::new(HugeIcon::Square, px(ICON), color).into_any_element(),
    }
}

impl AutomationsView {
    fn banner_press(
        &mut self,
        automation: &Automation,
        action: BannerAction,
        cx: &mut Context<Self>,
    ) {
        let id = automation.definition.id.clone();
        match action {
            BannerAction::Fix => self.fix_delivery(cx),
            BannerAction::AskAgent => self.act(AutomationAction::Fix(vec![id]), cx),
            BannerAction::Resume => self.set_enabled(&id, true, cx),
            BannerAction::UnarchiveAndResume => {
                if let Some(session_id) = automation.definition.target_session_id.clone() {
                    self.act(AutomationAction::UnarchiveAndResume { session_id }, cx);
                }
            }
            BannerAction::OpenRun => {
                if let Some(session_id) = automation
                    .failure
                    .as_ref()
                    .and_then(|failure| failure.session_id.clone())
                {
                    self.act(
                        AutomationAction::OpenRun {
                            session_id,
                            message_id: None,
                        },
                        cx,
                    );
                }
            }
        }
    }

    fn state_action_press(
        &mut self,
        automation: &Automation,
        action: StateBannerAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            StateBannerAction::Banner(action) => self.banner_press(automation, action, cx),
            StateBannerAction::OpenRun(open) => self.act(
                AutomationAction::OpenRun {
                    session_id: open.session_id,
                    message_id: open.message_id,
                },
                cx,
            ),
            StateBannerAction::StopRun(session_id) => self.stop_run(session_id, cx),
        }
    }

    pub(super) fn banner(
        &self,
        automation: &Automation,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = self.now();
        let look = automation_status_look(&StatusFacts::of(automation), &now);
        let latest_run = self.runs.iter().find(|run| {
            run.automation_id == automation.definition.id
                && (look.row != StatusRow::Running
                    || matches!(
                        run.status,
                        AutomationRunStatus::Running | AutomationRunStatus::Pending
                    ))
        });
        let banner = automation_state_banner(automation, &look, latest_run)?;
        let meta = banner.meta.map(|meta| state_banner_meta_line(meta, &now));
        let fill = match banner.tone {
            AutomationTone::Error => theme.failed_soft,
            AutomationTone::Warning => theme.needs_tint,
            AutomationTone::Live => theme.working.opacity(LIVE_TINT),
            AutomationTone::Success | AutomationTone::Neutral => theme.fill_subtle,
        };
        let selector = format!("automation-banner-{}", look.row.id());
        let actions: Vec<_> = banner
            .actions
            .into_iter()
            .map(|action| {
                let (label, icon) = state_action_label(&action);
                let pressed = automation.clone();
                Button::secondary(
                    SharedString::from(format!(
                        "banner-{}",
                        label.to_lowercase().replace(' ', "-")
                    )),
                    label,
                )
                .size(ButtonSize::Compact)
                .icon(icon)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.state_action_press(&pressed, action.clone(), cx)
                }))
            })
            .collect();
        let title = banner.title;
        let body = banner.body;
        Some(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .named(Role::Status, title.clone())
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x(px(COL_GAP))
                .gap_y(px(ROW_GAP))
                .min_h(px(MIN_HEIGHT))
                .pl(px(PAD_LEFT))
                .pr(px(PAD_RIGHT))
                .py(px(PAD_Y))
                .rounded(RADIUS_DESKTOP.md)
                .bg(fill)
                .text_step(PX_13)
                .line_height(gpui::relative(LINE))
                .text_color(theme.text_secondary)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(TEXT_MIN_WIDTH))
                        .gap(px(BODY_GAP))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x(px(HEAD_GAP))
                                .gap_y(px(BODY_GAP))
                                .child(leading_mark(banner.icon, banner.tone, theme))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text)
                                        .child(title),
                                )
                                .children(meta.filter(|meta| !meta.is_empty()).map(|meta| {
                                    div()
                                        .text_step(PX_12)
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(theme.text_tertiary)
                                        .child(meta)
                                })),
                        )
                        .when(!body.is_empty(), |column| {
                            column.child(
                                div()
                                    .pl(px(BODY_INDENT))
                                    .text_color(theme.text_secondary)
                                    .child(clock_times_in(&body, now.clock, now.text)),
                            )
                        }),
                )
                .when(!actions.is_empty(), |card| {
                    card.child(
                        div()
                            .flex()
                            .min_w_0()
                            .max_w_full()
                            .flex_wrap()
                            .items_center()
                            .gap(px(HEAD_GAP))
                            .children(actions),
                    )
                })
                .into_any_element(),
        )
    }
}
