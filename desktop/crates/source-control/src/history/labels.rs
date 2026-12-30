use gpui::{
    AnyElement, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use minicode_app_client::rules::git_rules::commit_labels::{CommitLabel, LABELS_SHOWN, LabelKind};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_10, TextStep, TypeScaled};

use super::lane_color;
use super::row::text_width;

pub(super) const TITLE_MIN: f32 = 120.;
pub(super) const LABELS_INSET: f32 = 6.;
pub(super) const LABEL_GAP: f32 = 4.;
const LABEL_HEIGHT: f32 = 16.;
const LABEL_MAX: f32 = 104.;
const LABEL_TEXT: TextStep = PX_10;
const LABEL_ICON: f32 = 10.;
const LABEL_ICON_GAP: f32 = 2.;
const NAMED_PAD: f32 = 6.;
const GLYPH_PAD: f32 = 3.;
const MORE_PAD: f32 = 5.;
const LABEL_TINT: f32 = 0.16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) named: usize,
    pub(super) glyph: bool,
    pub(super) hidden: usize,
}

pub(super) fn plan(
    count: usize,
    compact: bool,
    room: f32,
    named: impl Fn(usize) -> f32,
    more: impl Fn(usize) -> f32,
) -> Plan {
    if count == 0 {
        return Plan {
            named: 0,
            glyph: false,
            hidden: 0,
        };
    }
    if !compact {
        for shown in (1..=count.min(LABELS_SHOWN)).rev() {
            let hidden = count - shown;
            let labels: f32 = (0..shown).map(&named).sum();
            let count_room = if hidden > 0 {
                LABEL_GAP + more(hidden)
            } else {
                0.
            };
            let need = LABELS_INSET + labels + LABEL_GAP * (shown - 1) as f32 + count_room;
            if need <= room {
                return Plan {
                    named: shown,
                    glyph: false,
                    hidden,
                };
            }
        }
    }
    Plan {
        named: 0,
        glyph: true,
        hidden: count - 1,
    }
}

pub(super) fn glyph(kind: LabelKind) -> HugeIcon {
    match kind {
        LabelKind::Tag => HugeIcon::Tag,
        LabelKind::Remote => HugeIcon::Cloud,
        LabelKind::Branch => HugeIcon::GitBranch,
    }
}

pub(super) fn named_width(window: &Window, label: &CommitLabel) -> f32 {
    let text = text_width(window, LABEL_TEXT, &label.name);
    (NAMED_PAD * 2. + LABEL_ICON + LABEL_ICON_GAP + text).min(LABEL_MAX)
}

pub(super) fn more_width(window: &Window, hidden: usize) -> f32 {
    MORE_PAD * 2. + text_width(window, LABEL_TEXT, &more_text(hidden))
}

fn more_text(hidden: usize) -> String {
    format!("+{hidden}")
}

pub(super) fn every_label(labels: &[CommitLabel]) -> String {
    labels
        .iter()
        .map(CommitLabel::spoken)
        .collect::<Vec<_>>()
        .join("\n")
}

fn tint(label: &CommitLabel, theme: &Theme) -> (Hsla, Hsla) {
    match label.color {
        Some(color) => {
            let lane = lane_color(color);
            (lane.opacity(LABEL_TINT), lane)
        }
        None => (theme.fill_control, theme.text_tertiary),
    }
}

fn pill(selector: String) -> gpui::Div {
    div()
        .debug_selector(move || selector.clone())
        .h(px(LABEL_HEIGHT))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(LABEL_ICON_GAP))
        .rounded(RADIUS_DESKTOP.xs)
        .text_step(LABEL_TEXT)
        .line_height(gpui::relative(1.))
}

pub(super) fn render_labels(
    index: usize,
    labels: &[CommitLabel],
    plan: Plan,
    theme: &Theme,
) -> Option<AnyElement> {
    let first = labels.first()?;
    let every = every_label(labels);
    let tooltip = || minicode_ui::tooltip::tooltip(every.clone());
    let shown: Vec<AnyElement> = if plan.glyph {
        let (background, ink) = tint(first, theme);
        vec![
            pill(format!("history-label-{index}-0"))
                .id(("history-label", index * LABELS_SHOWN))
                .named(Role::Image, first.spoken())
                .tooltip(tooltip())
                .px(px(GLYPH_PAD))
                .bg(background)
                .child(Icon::new(glyph(first.kind), px(LABEL_ICON), ink))
                .into_any_element(),
        ]
    } else {
        labels[..plan.named]
            .iter()
            .enumerate()
            .map(|(slot, label)| {
                named_label(
                    format!("history-label-{index}-{slot}"),
                    format!("history-label-name-{index}-{slot}"),
                    ElementId::NamedInteger(
                        "history-label".into(),
                        (index * LABELS_SHOWN + slot) as u64,
                    ),
                    label,
                    every.clone(),
                    theme,
                )
            })
            .collect()
    };
    let more = (plan.hidden > 0).then(|| {
        pill(format!("history-labels-more-{index}"))
            .id(("history-labels-more", index))
            .named(Role::Image, format!("{} more labels", plan.hidden))
            .tooltip(tooltip())
            .px(px(MORE_PAD))
            .bg(theme.fill_control)
            .text_color(theme.text_tertiary)
            .child(more_text(plan.hidden))
            .into_any_element()
    });
    Some(
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(LABEL_GAP))
            .ml(px(LABELS_INSET))
            .children(shown)
            .children(more)
            .into_any_element(),
    )
}

pub(super) fn named_label(
    selector: String,
    name_selector: String,
    id: ElementId,
    label: &CommitLabel,
    tooltip: String,
    theme: &Theme,
) -> AnyElement {
    let (background, ink) = tint(label, theme);
    pill(selector)
        .id(id)
        .named(Role::Image, label.spoken())
        .tooltip(minicode_ui::tooltip::tooltip(tooltip))
        .min_w_0()
        .max_w(px(LABEL_MAX))
        .px(px(NAMED_PAD))
        .bg(background)
        .text_color(ink)
        .child(Icon::new(glyph(label.kind), px(LABEL_ICON), ink))
        .child(
            div()
                .debug_selector(move || name_selector.clone())
                .min_w_0()
                .truncate()
                .child(label.name.clone()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widths(named: &'static [f32]) -> impl Fn(usize) -> f32 {
        move |slot| named[slot]
    }

    const MORE: f32 = 20.;

    fn more(_: usize) -> f32 {
        MORE
    }

    #[test]
    fn the_second_label_gives_way_first_then_the_first_name_and_the_count_stays() {
        let named = widths(&[60., 50.]);
        let both = LABELS_INSET + 60. + LABEL_GAP + 50. + LABEL_GAP + MORE;
        let one = LABELS_INSET + 60. + LABEL_GAP + MORE;
        assert_eq!(
            plan(5, false, both, &named, more),
            Plan {
                named: 2,
                glyph: false,
                hidden: 3
            }
        );
        assert_eq!(
            plan(5, false, both - 1., &named, more),
            Plan {
                named: 1,
                glyph: false,
                hidden: 4
            },
            "the first label lost its name before the second label went"
        );
        assert_eq!(
            plan(5, false, one - 1., &named, more),
            Plan {
                named: 0,
                glyph: true,
                hidden: 4
            }
        );
        assert_eq!(
            plan(5, false, -50., &named, more),
            Plan {
                named: 0,
                glyph: true,
                hidden: 4
            },
            "no room still keeps the glyph and the count"
        );
    }

    #[test]
    fn two_labels_need_no_count_and_a_narrow_pane_draws_one_glyph() {
        let named = widths(&[60., 50.]);
        let both = LABELS_INSET + 60. + LABEL_GAP + 50.;
        assert_eq!(
            plan(2, false, both, &named, more),
            Plan {
                named: 2,
                glyph: false,
                hidden: 0
            }
        );
        assert_eq!(
            plan(2, true, 1000., &named, more),
            Plan {
                named: 0,
                glyph: true,
                hidden: 1
            }
        );
        assert_eq!(
            plan(1, true, 1000., &named, more),
            Plan {
                named: 0,
                glyph: true,
                hidden: 0
            }
        );
        assert_eq!(plan(0, false, 1000., &named, more).hidden, 0);
    }
}
