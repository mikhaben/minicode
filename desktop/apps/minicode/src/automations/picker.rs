use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use minicode_app_client::rules::automation_templates::{
    AutomationTemplate, TEMPLATE_CATEGORIES, TemplateIcon, templates_for,
};
use minicode_app_client::rules::automations::{
    Schedule, automation_event_label, automation_schedule_label,
};
use minicode_connection::minicode_protocol::automations::AutomationTriggerKind;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{LEADING_TIGHT, PX_11_5, PX_13, PX_14, PX_20, TextStep, TypeScaled};

use super::AutomationsView;
use super::trigger_name;
use super::view::trigger_mark;

pub const PICKER_TITLE: &str = "New automation";
pub const SCRATCH: &str = "Start from scratch";
const SCRATCH_DESCRIPTION: &str = "Write your own instructions and choose a trigger.";
const PAGE_MAX: f32 = 1024.;
const PAGE_X: f32 = 32.;
const PAGE_TOP: f32 = 20.;
const PAGE_BOTTOM: f32 = 40.;
const TITLE: TextStep = PX_20.with_leading(LEADING_TIGHT);
const CHIPS_TOP: f32 = 16.;
const CHIP_GAP: f32 = 6.;
const CHIP_HEIGHT: f32 = 28.;
const CHIP_X: f32 = 12.;
const GRID_TOP: f32 = 16.;
const GRID_GAP: f32 = 12.;
const CARD_BASIS: f32 = 280.;
const MOST_COLUMNS: usize = 3;
const CARD_MIN_HEIGHT: f32 = 148.;
const CARD_PAD: f32 = 16.;
const CARD_GAP: f32 = 12.;
const BADGE: f32 = 36.;
const BADGE_ICON: f32 = 16.;
const LINE_TOP: f32 = 4.;
const PILL_HEIGHT: f32 = 22.;
const PILL_X: f32 = 8.;
const CHIP_ICON: f32 = 12.;

fn template_icon(icon: TemplateIcon) -> HugeIcon {
    match icon {
        TemplateIcon::Search => HugeIcon::Search,
        TemplateIcon::Alert => HugeIcon::AlertCircle,
        TemplateIcon::File => HugeIcon::File,
        TemplateIcon::Check => HugeIcon::CheckCircle,
        TemplateIcon::Lock => HugeIcon::Lock,
        TemplateIcon::PullRequest => HugeIcon::GitPullRequest,
        TemplateIcon::Inbox => HugeIcon::Inbox,
        TemplateIcon::Gauge => HugeIcon::Gauge,
        TemplateIcon::Terminal => HugeIcon::Terminal,
        TemplateIcon::Note => HugeIcon::StickyNote,
    }
}

fn badge(icon: HugeIcon, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .size(px(BADGE))
        .items_center()
        .justify_center()
        .rounded(RADIUS_DESKTOP.md)
        .bg(theme.fill_control)
        .child(Icon::new(icon, px(BADGE_ICON), theme.text_secondary))
}

fn card_text(name: &'static str, description: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(
            div()
                .text_step(PX_14)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(name),
        )
        .child(
            div()
                .mt(px(LINE_TOP))
                .text_step(PX_13)
                .text_color(theme.text_tertiary)
                .child(description),
        )
}

impl AutomationsView {
    pub fn template_chip(&self, template: &AutomationTemplate) -> String {
        let trigger = &template.trigger;
        match trigger.kind {
            AutomationTriggerKind::Time => automation_schedule_label(
                &Schedule {
                    kind: trigger.schedule_kind,
                    minute: trigger.minute,
                    time: trigger.time,
                    day_of_week: trigger.day_of_week,
                    cron: None,
                },
                self.clock.format,
                self.clock.text.as_ref(),
            ),
            kind => automation_event_label(kind, trigger.event)
                .unwrap_or(trigger_name(kind))
                .to_owned(),
        }
    }

    fn picker_card(
        &self,
        id: SharedString,
        dashed: bool,
        name: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let hover_fill = theme.fill_hover;
        div()
            .id(id.clone())
            .relative()
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some(id.clone()),
                name.into(),
            ))
            .debug_selector(move || id.to_string())
            .named(gpui::Role::Button, name)
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(CARD_GAP))
            .flex_grow(1.)
            .flex_basis(px(CARD_BASIS))
            .min_w_0()
            .min_h(px(CARD_MIN_HEIGHT))
            .p(px(CARD_PAD))
            .rounded(RADIUS_DESKTOP.lg)
            .border_1()
            .when(dashed, |card| card.border_dashed())
            .border_color(theme.stroke_control)
            .hover(move |card| card.bg(hover_fill))
            .reachable(minicode_outline(theme))
    }

    pub(super) fn picker(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let chips = TEMPLATE_CATEGORIES.map(|(category, label)| {
            let selected = category == self.category;
            let (hover_fill, hover_ink) = (theme.fill_hover, theme.text);
            let id = SharedString::from(format!("automation-category-{category:?}").to_lowercase());
            div()
                .id(id.clone())
                .relative()
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(id),
                    label.into(),
                ))
                .named(gpui::Role::Tab, label)
                .aria_selected(selected)
                .cursor_pointer()
                .flex()
                .items_center()
                .h(px(CHIP_HEIGHT))
                .px(px(CHIP_X))
                .rounded_full()
                .text_step(PX_13)
                .when(selected, |chip| {
                    chip.bg(theme.text)
                        .text_color(theme.bg)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |chip| {
                    chip.text_color(theme.text_tertiary)
                        .hover(move |chip| chip.bg(hover_fill).text_color(hover_ink))
                })
                .reachable(minicode_outline(theme))
                .on_click(cx.listener(move |view, _, _, cx| view.set_category(category, cx)))
                .child(label)
        });
        let scratch = self
            .picker_card("automation-scratch".into(), true, SCRATCH, theme, cx)
            .on_click(cx.listener(|view, _, _, cx| view.begin_blank(cx)))
            .child(badge(HugeIcon::Plus, theme))
            .child(card_text(SCRATCH, SCRATCH_DESCRIPTION, theme));
        let templates = templates_for(self.category)
            .into_iter()
            .map(|template| {
                let chip = self.template_chip(template);
                self.picker_card(
                    format!("automation-template-{}", template.id).into(),
                    false,
                    template.name,
                    theme,
                    cx,
                )
                .on_click(cx.listener(move |view, _, _, cx| view.begin_from_template(template, cx)))
                .child(badge(template_icon(template.icon), theme))
                .child(card_text(template.name, template.description, theme))
                .child(
                    div()
                        .mt_auto()
                        .flex()
                        .flex_none()
                        .self_start()
                        .max_w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(CHIP_GAP))
                        .h(px(PILL_HEIGHT))
                        .px(px(PILL_X))
                        .rounded_full()
                        .bg(theme.fill_control)
                        .text_step(PX_11_5)
                        .text_color(theme.text_tertiary)
                        .child(trigger_mark(
                            template.trigger.kind,
                            CHIP_ICON,
                            theme.text_tertiary,
                        ))
                        .child(div().min_w_0().truncate().child(chip)),
                )
                .into_any_element()
            })
            .collect::<Vec<_>>();
        let fillers = (1..MOST_COLUMNS).map(|_| {
            div()
                .flex_grow(1.)
                .flex_basis(px(CARD_BASIS))
                .min_w_0()
                .h_0()
        });
        div()
            .id("automation-picker")
            .debug_selector(|| "automation-picker".to_owned())
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.detail_scroll)
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(PAGE_MAX))
                    .px(px(PAGE_X))
                    .pt(px(PAGE_TOP))
                    .pb(px(PAGE_BOTTOM))
                    .child(
                        div()
                            .text_step(TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(PICKER_TITLE),
                    )
                    .child(
                        div()
                            .id("automation-categories")
                            .named(gpui::Role::TabList, "Example categories")
                            .mt(px(CHIPS_TOP))
                            .flex()
                            .flex_wrap()
                            .gap(px(CHIP_GAP))
                            .children(chips),
                    )
                    .child(
                        div()
                            .mt(px(GRID_TOP))
                            .flex()
                            .flex_wrap()
                            .gap(px(GRID_GAP))
                            .child(scratch)
                            .children(templates)
                            .children(fillers),
                    ),
            )
            .into_any_element()
    }
}
