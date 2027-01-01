use gpui::{
    AnyElement, App, Context, Div, FontWeight, Role, SharedString, div, prelude::*, px, relative,
};
use minicode_app_client::rules::{SessionBadges, session_badges};
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::TypeScaled;

use super::workspace::{BUBBLE_HEIGHT, BUBBLE_TEXT, bubble_glass};
use super::{ABOVE_GAP, Composer};

pub const BADGES: &str = "composer-badges";
pub const MORE_BADGES: &str = "composer-badge-more";
const BADGE_PAD: f32 = 10.;

pub(super) fn badge_pills(badges: &SessionBadges) -> Vec<(String, String)> {
    let mut pills: Vec<(String, String)> = badges
        .shown
        .iter()
        .map(|badge| (format!("composer-badge-{}", badge.key), badge.text.clone()))
        .collect();
    if badges.more > 0 {
        pills.push((MORE_BADGES.to_owned(), format!("+{}", badges.more)));
    }
    pills
}

impl Composer {
    pub(super) fn follow_badges(&mut self, host: &HostSession) {
        self.badges = session_badges(&host.attributes);
    }

    pub(super) fn render_badges(
        &self,
        theme: &Theme,
        floats: bool,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let float = |pill: AnyElement| {
            if floats {
                minicode_ui::orb::occluding(pill).into_any_element()
            } else {
                pill
            }
        };
        let jobs = self.render_jobs_entry(theme, cx).map(float);
        if self.queued_editor.is_some() || self.badges.shown.is_empty() {
            return jobs.map(|jobs| div().ml_auto().flex_none().child(jobs).into_any_element());
        }
        let share = relative(1. / self.badges.shown.len() as f32);
        let mut pills = badge_pills(&self.badges)
            .into_iter()
            .map(|(id, text)| pill(id, text, theme, cx))
            .map(float);
        let shown: Vec<Div> = pills
            .by_ref()
            .take(self.badges.shown.len())
            .map(|pill| cell(pill).min_w_0().max_w(share))
            .collect();
        let more: Vec<Div> = pills.map(|pill| cell(pill).flex_none()).collect();
        let label = if jobs.is_some() {
            "Jobs and badges"
        } else {
            "Badges"
        };
        Some(
            div()
                .id(BADGES)
                .debug_selector(|| BADGES.to_owned())
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_end()
                .named(Role::Group, label)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .justify_end()
                        .children(jobs.map(|jobs| cell(jobs).flex_none()))
                        .children(shown),
                )
                .children(more)
                .into_any_element(),
        )
    }
}

fn cell(pill: AnyElement) -> Div {
    div().flex().pl(px(ABOVE_GAP)).child(pill)
}

fn pill(id: String, text: String, theme: &Theme, cx: &App) -> AnyElement {
    let selector = id.clone();
    let probe = minicode_ui::locator::surface(cx, id.clone(), text.clone());
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .relative()
        .flex()
        .min_w_0()
        .items_center()
        .h(px(BUBBLE_HEIGHT))
        .px(px(BADGE_PAD))
        .map(|pill| bubble_glass(pill, theme, cx))
        .text_step(BUBBLE_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_secondary)
        .children(probe)
        .child(div().min_w_0().truncate().child(text))
        .into_any_element()
}
