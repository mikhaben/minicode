use gpui::{
    AnyElement, FontWeight, IntoElement, ParentElement, Pixels, Styled, div, prelude::*, px,
    relative,
};
use minicode_theme::MiniTokens;
use minicode_ui::{Icon, LucideIcon, tabular_nums};

use crate::app::card_ring;
use crate::cards::{CardKind, StageFlight, StageTile, StageView};
use minicode_ui::type_scale::{
    PX_12, PX_13, PX_14, PX_15, PX_17, PX_22, PX_52, TextStep, TypeScaled,
};

const STACK_GAP: f32 = 32.;
const BIG_MIN: f32 = 96.;
const BIG_MAX: f32 = 168.;
const BIG_CQW: f32 = 0.11;
const BIG_LINE: f32 = 0.86;
const BIG_TRACK_EM: f32 = -0.06;
const DIM_SHARE: f32 = 0.42;
const DIM_TRACK_EM: f32 = -0.03;
const SUB_SIZE: TextStep = PX_17;
const STAT_LABEL: TextStep = PX_12;
const STAT_VALUE: TextStep = PX_22;
const STAT_LINE: f32 = 1.1;
const STAT_TRACK_EM: f32 = -0.02;
const CARD_PAD: f32 = 16.;
const CHART_BARS: f32 = 200.;
const CHART_FULL_PERCENT: f32 = 24.;
const BAR_MIN: f32 = 6.;
const BAR_LABEL_RISE: f32 = 24.;
const CHART_TEXT: TextStep = PX_13;
const TODAY_OPACITY: f32 = 0.55;
const TILE_GAP: f32 = 8.;
const FIRST_TILE_MIN: f32 = 220.;
const TILE_ICON_BOX: f32 = 42.;
const TILE_ICON: f32 = 22.;
const TIME_SIZE: TextStep = PX_12;
const TITLE_TOP: f32 = 16.;
const TITLE_SIZE: TextStep = PX_15;
const TILE_BIG: TextStep = PX_52;
const TILE_BIG_TRACK_EM: f32 = -0.045;
const TILE_SUB: TextStep = PX_14;
const TILE_SUB_LINE: f32 = 1.45;
const MUTED: f32 = 0.75;
const METER_HEIGHT: f32 = 12.;
const ROUTE_SIZE: TextStep = PX_15;
const ROUTE_RULE_OPACITY: f32 = 0.25;

pub fn stage(t: &MiniTokens, stage: &StageView, kind: CardKind, width: Pixels) -> AnyElement {
    match kind {
        CardKind::Usage => usage(t, stage, width).into_any_element(),
        CardKind::Brief => tiles(stage.tiles.iter().map(|tile| brief_tile(t, tile))),
        CardKind::Flights => tiles(stage.flights.iter().map(|flight| flight_tile(t, flight))),
    }
}

fn big_size(width: Pixels) -> f32 {
    (width.as_f32() * BIG_CQW).clamp(BIG_MIN, BIG_MAX)
}

fn usage(t: &MiniTokens, stage: &StageView, width: Pixels) -> impl IntoElement {
    let big = big_size(width);
    div()
        .flex()
        .flex_col()
        .gap(px(STACK_GAP))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .mt(px(12.))
                        .mb(px(8.))
                        .font_family(t.font_num)
                        .font_weight(t.num_weight)
                        .font_features(tabular_nums())
                        .line_height(relative(BIG_LINE))
                        .child(
                            div()
                                .text_size(px(big))
                                .letter_spacing(px(big * BIG_TRACK_EM))
                                .child(stage.total.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(big * DIM_SHARE))
                                .letter_spacing(px(big * DIM_SHARE * DIM_TRACK_EM))
                                .text_color(t.ink3)
                                .child(stage.fraction.clone()),
                        ),
                )
                .child(
                    div()
                        .text_step(SUB_SIZE)
                        .text_color(t.ink2)
                        .child(stage.sub.clone()),
                )
                .child(
                    div()
                        .mt(px(STACK_GAP))
                        .grid()
                        .grid_cols(2)
                        .gap(px(TILE_GAP))
                        .children(
                            stage
                                .stats
                                .iter()
                                .map(|(title, value)| stat(t, title, value)),
                        ),
                ),
        )
        .child(chart(t, stage))
}

fn stat(t: &MiniTokens, title: &str, value: &str) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .p(px(CARD_PAD))
        .rounded(t.r_lg)
        .bg(t.surface)
        .shadow(vec![card_ring(t)])
        .child(
            div()
                .text_step(STAT_LABEL)
                .text_color(t.ink3)
                .child(title.to_owned()),
        )
        .child(
            div()
                .font_family(t.font_num)
                .font_weight(t.num_weight)
                .text_step(STAT_VALUE)
                .line_height(relative(STAT_LINE))
                .letter_spacing(px(STAT_VALUE.size() * STAT_TRACK_EM))
                .whitespace_nowrap()
                .child(value.to_owned()),
        )
}

fn chart(t: &MiniTokens, stage: &StageView) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .justify_end()
        .pt(px(32.))
        .px(px(16.))
        .pb(px(16.))
        .rounded(t.r_xl)
        .bg(t.surface)
        .shadow(vec![card_ring(t)])
        .child(
            div()
                .mt(px(32.))
                .mb(px(8.))
                .h(px(CHART_BARS))
                .flex()
                .items_end()
                .gap(px(8.))
                .children(
                    stage
                        .days
                        .iter()
                        .map(|(_, value, today)| bar(t, *value, *today)),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .text_step(CHART_TEXT)
                .text_color(t.ink3)
                .children(stage.days.iter().map(|(day, _, _)| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .justify_center()
                        .child(day.clone())
                })),
        )
}

fn bar(t: &MiniTokens, value: f32, today: bool) -> impl IntoElement {
    let filled = value > 0.;
    let height = if filled {
        (value / CHART_FULL_PERCENT * CHART_BARS).max(BAR_MIN)
    } else {
        BAR_MIN
    };
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .justify_end()
        .when(filled, |column| {
            column.child(
                div()
                    .absolute()
                    .top(px(-BAR_LABEL_RISE))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .whitespace_nowrap()
                    .text_step(CHART_TEXT)
                    .text_color(t.ink2)
                    .font_features(tabular_nums())
                    .child(format!("{value}%")),
            )
        })
        .child(
            div()
                .h(px(height))
                .rounded(t.r_sm)
                .bg(if filled { t.chart } else { t.chart2 })
                .when(filled && today, |fill| fill.opacity(TODAY_OPACITY)),
        )
}

fn tiles(tiles: impl Iterator<Item = gpui::Div>) -> AnyElement {
    div()
        .grid()
        .grid_cols(2)
        .gap(px(TILE_GAP))
        .children(tiles.enumerate().map(|(index, tile)| {
            if index == 0 {
                tile.col_span_full().min_h(px(FIRST_TILE_MIN))
            } else {
                tile
            }
        }))
        .into_any_element()
}

struct TileLook {
    fill: gpui::Hsla,
    ink: gpui::Hsla,
    icon_fill: gpui::Hsla,
    time_ring: gpui::Hsla,
    muted: bool,
    ring: bool,
}

fn look(t: &MiniTokens, hot: bool, best: bool) -> TileLook {
    match (hot, best) {
        (true, _) => TileLook {
            fill: t.attn,
            ink: t.attn_ink,
            icon_fill: t.tint_dark,
            time_ring: t.tint_dark,
            muted: true,
            ring: false,
        },
        (_, true) => TileLook {
            fill: t.accent,
            ink: t.accent_ink,
            icon_fill: t.tint_dark,
            time_ring: t.tint_dark,
            muted: true,
            ring: false,
        },
        _ => TileLook {
            fill: t.surface,
            ink: t.ink,
            icon_fill: t.sunk,
            time_ring: t.line2,
            muted: false,
            ring: true,
        },
    }
}

fn tile(t: &MiniTokens, look: &TileLook, icon: LucideIcon, time: Option<String>) -> gpui::Div {
    let quiet = if look.muted { look.ink } else { t.ink2 };
    div()
        .flex()
        .flex_col()
        .gap(px(TILE_GAP))
        .min_w_0()
        .p(px(CARD_PAD))
        .rounded(t.r_xl)
        .bg(look.fill)
        .text_color(look.ink)
        .when(look.ring, |tile| tile.shadow(vec![card_ring(t)]))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .mb_auto()
                .child(
                    div()
                        .size(px(TILE_ICON_BOX))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(look.icon_fill)
                        .child(Icon::new(icon, px(TILE_ICON), look.ink)),
                )
                .children(time.map(|time| {
                    div()
                        .py(px(8.))
                        .px(px(12.))
                        .rounded_full()
                        .border_1()
                        .border_color(look.time_ring)
                        .text_step(TIME_SIZE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(quiet)
                        .when(look.muted, |time| time.opacity(MUTED))
                        .whitespace_nowrap()
                        .child(time)
                })),
        )
}

fn title(text: &str) -> impl IntoElement {
    div()
        .mt(px(TITLE_TOP))
        .text_step(TITLE_SIZE)
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.to_owned())
}

fn big(t: &MiniTokens, text: String) -> impl IntoElement {
    div()
        .font_family(t.font_num)
        .font_weight(t.num_weight)
        .text_step(TILE_BIG)
        .line_height(relative(1.))
        .letter_spacing(px(TILE_BIG.size() * TILE_BIG_TRACK_EM))
        .child(text)
}

fn sub(t: &MiniTokens, look: &TileLook, text: String) -> impl IntoElement {
    div()
        .text_step(TILE_SUB)
        .line_height(relative(TILE_SUB_LINE))
        .text_color(if look.muted { look.ink } else { t.ink2 })
        .when(look.muted, |sub| sub.opacity(MUTED))
        .child(text)
}

fn brief_tile(t: &MiniTokens, tile_data: &StageTile) -> gpui::Div {
    let look = look(t, tile_data.hot, false);
    tile(
        t,
        &look,
        tile_data.icon,
        Some(
            tile_data
                .time
                .clone()
                .unwrap_or_else(|| "Unavailable".to_owned()),
        ),
    )
    .child(title(&tile_data.title))
    .child(big(t, tile_data.value.clone()))
    .children(tile_data.detail.clone().map(|text| sub(t, &look, text)))
    .children(tile_data.meter.map(|meter| {
        div()
            .mt(px(TILE_GAP))
            .h(px(METER_HEIGHT))
            .rounded_full()
            .bg(t.chart2)
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(relative(meter / 100.))
                    .rounded_full()
                    .bg(t.chart),
            )
    }))
}

fn flight_tile(t: &MiniTokens, flight: &StageFlight) -> gpui::Div {
    let look = look(t, false, flight.pick.is_some());
    tile(t, &look, LucideIcon::Send, flight.pick.clone())
        .child(title(&flight.airline))
        .child(big(t, format!("€{}", flight.price)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(TILE_GAP))
                .mt(px(8.))
                .mb(px(2.))
                .font_features(tabular_nums())
                .text_step(ROUTE_SIZE)
                .font_weight(FontWeight(650.))
                .child(flight.depart.clone())
                .child(
                    div()
                        .flex_1()
                        .h(px(2.))
                        .rounded_full()
                        .bg(look.ink)
                        .opacity(ROUTE_RULE_OPACITY),
                )
                .child(flight.arrive.clone()),
        )
        .child(sub(t, &look, flight.description.clone()))
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::big_size;

    #[test]
    fn the_big_number_follows_eleven_percent_of_the_column_between_96_and_168() {
        assert_eq!(big_size(px(500.)), 96.);
        assert_eq!(big_size(px(1200.)), 132.);
        assert_eq!(big_size(px(2000.)), 168.);
    }
}
