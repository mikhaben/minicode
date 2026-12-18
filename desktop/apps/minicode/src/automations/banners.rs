use gpui::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::*, px,
};
pub use minicode_app_client::rules::automation_status::{
    ASK_AGENT_TO_FIX, FIX, OPEN_RUN, UNARCHIVE_AND_RESUME,
};
use minicode_app_client::rules::automation_status::{
    AutomationTone, BannerAction, StatusFacts, automation_banner, automation_status_look,
    banner_meta_line,
};
use minicode_app_client::rules::time::clock_times_in;
pub use minicode_app_client::rules::time::spoken_time;
use minicode_connection::minicode_protocol::automations::Automation;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};
use minicode_ui::{Button, ButtonSize};

use super::{AutomationAction, AutomationsView};

const GAP: f32 = 10.;
const HEAD_GAP: f32 = 8.;
const PAD_X: f32 = 14.;
const PAD_Y: f32 = 12.;
const ICON: f32 = 15.;
const LINE: f32 = 1.5;
const ERROR_LINE: f32 = 0.24;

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

    pub(super) fn banner(
        &self,
        automation: &Automation,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = self.now();
        let look = automation_status_look(&StatusFacts::of(automation), &now);
        let banner = automation_banner(automation, &look)?;
        let meta = banner.meta.map(|meta| banner_meta_line(meta, &now));
        let (fill, line, mark) = match banner.tone {
            AutomationTone::Error => (
                theme.failed_soft,
                theme.failed.opacity(ERROR_LINE),
                theme.failed,
            ),
            AutomationTone::Warning => (theme.needs_tint, theme.needs_line, theme.needs),
            _ => (
                theme.fill_control,
                theme.stroke_separator,
                theme.text_tertiary,
            ),
        };
        let selector = format!("automation-banner-{}", look.row.id());
        let actions = banner.actions.iter().map(|action| {
            let (label, icon) = banner_action_label(*action);
            let pressed = automation.clone();
            let action = *action;
            Button::secondary(
                SharedString::from(format!("banner-{}", label.to_lowercase().replace(' ', "-"))),
                label,
            )
            .size(ButtonSize::Compact)
            .icon(icon)
            .on_click(cx.listener(move |view, _, _, cx| view.banner_press(&pressed, action, cx)))
        });
        Some(
            div()
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .gap(px(GAP))
                .px(px(PAD_X))
                .py(px(PAD_Y))
                .rounded(RADIUS_DESKTOP.md)
                .bg(fill)
                .border_1()
                .border_color(line)
                .text_step(PX_13)
                .line_height(gpui::relative(LINE))
                .text_color(theme.text_secondary)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(HEAD_GAP))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(Icon::new(
                            if banner.alert {
                                HugeIcon::AlertCircle
                            } else {
                                HugeIcon::Pause
                            },
                            px(ICON),
                            mark,
                        ))
                        .child(banner.title)
                        .children(meta.map(|meta| {
                            div()
                                .text_step(PX_12)
                                .font_weight(FontWeight::NORMAL)
                                .text_color(theme.text_faint)
                                .child(meta)
                        })),
                )
                .when(!banner.body.is_empty(), |card| {
                    card.child(clock_times_in(&banner.body, now.clock, now.text))
                })
                .child(div().flex().flex_wrap().gap(px(HEAD_GAP)).children(actions))
                .into_any_element(),
        )
    }
}
