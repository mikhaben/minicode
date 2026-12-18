use std::collections::HashMap;

use gpui::{
    AnyElement, BoxShadow, FontWeight, HighlightStyle, IntoElement, ParentElement, Styled,
    StyledText, div, point, prelude::*, px, relative,
};
use minicode_theme::MiniTokens;
use minicode_ui::{Icon, LucideIcon, tabular_nums};
use serde::Deserialize;

use crate::app::card_ring;
use minibot_native::pressable::Pressable;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{
    PX_11, PX_12, PX_13, PX_14, PX_15, PX_22, PX_46, TextStep, TypeScaled,
};

const PREVIEW_DATA: &str = include_str!("../../../../packages/minibot/preview/preview-data.json");

const CARD_WIDTH: f32 = 560.;
const CARD_PAD: f32 = 16.;
const HEAD_HEIGHT: f32 = 34.;
const EXPAND_ICON: f32 = 16.;
const SOURCE_SIZE: TextStep = PX_12;
const SOURCE_ICON: f32 = 14.;
const BODY_SIZE: TextStep = PX_15;
const BODY_LINE: f32 = 1.5;
const BIG_SIZE: TextStep = PX_46;
const BIG_LINE: f32 = 0.95;
const BIG_TRACK_EM: f32 = -0.04;
const BIG_UNIT_TRACK_EM: f32 = -0.02;
const SUB_SIZE: TextStep = PX_13;
const SMALL_SIZE: TextStep = PX_11;
const BARS_HEIGHT: f32 = 112.;
const BAR_FULL_PERCENT: f32 = 24.;
const BAR_MIN: f32 = 6.;
const BAR_LABEL_RISE: f32 = 20.;
const TODAY_OPACITY: f32 = 0.55;
const PILL_HEIGHT: f32 = 30.;
const PILL_ICON: f32 = 14.;
const BRIEF_ICON_BOX: f32 = 34.;
const BRIEF_ICON: f32 = 17.;
const FLIGHT_TITLE_SIZE: TextStep = PX_14;
const PRICE_SIZE: TextStep = PX_22;
const PRICE_TRACK_EM: f32 = -0.03;
const BEST_FILL: f32 = 0.14;
const BEST_RING: f32 = 0.45;
const BEST_RING_WIDTH: f32 = 1.5;
const TRAVEL_DATE: &str = "14 Nov";
const BRIEF_METER: f32 = 64.;
const RESET_TIME: &str = "Mon 09:00";
const CODEX_SHARE: &str = "22%";

#[derive(Deserialize)]
struct Preview {
    data: PreviewData,
}

#[derive(Deserialize)]
struct PreviewData {
    usage: Vec<UsageRow>,
    stage: Stage,
    flights: Vec<FlightRow>,
    mini: Mini,
}

#[derive(Deserialize)]
struct UsageRow {
    d: String,
    #[serde(default)]
    v: Option<f32>,
    #[serde(default)]
    today: bool,
}

#[derive(Deserialize)]
struct Stage {
    usage: StageUsage,
    brief: Vec<BriefRow>,
}

#[derive(Deserialize)]
struct StageUsage {
    value: String,
    sub: String,
    #[serde(default)]
    stats: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct BriefRow {
    title: String,
    #[serde(default)]
    time: Option<String>,
    value: String,
    #[serde(default)]
    sub: Option<String>,
}

#[derive(Deserialize)]
struct FlightRow {
    airline: String,
    desc: String,
    depart: String,
    arrive: String,
    price: String,
    best: bool,
}

#[derive(Deserialize)]
struct Mini {
    name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CardKind {
    Usage,
    Brief,
    Flights,
}

pub const CARD_KINDS: [CardKind; 3] = [CardKind::Usage, CardKind::Brief, CardKind::Flights];

impl CardKind {
    pub fn id(self) -> &'static str {
        match self {
            CardKind::Usage => "usage",
            CardKind::Brief => "brief",
            CardKind::Flights => "flights",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            CardKind::Usage => "Claude this week",
            CardKind::Brief => "Today’s brief",
            CardKind::Flights => "Flights",
        }
    }

    pub fn icon(self) -> LucideIcon {
        match self {
            CardKind::Usage => LucideIcon::ChartColumn,
            CardKind::Brief => LucideIcon::Sun,
            CardKind::Flights => LucideIcon::Send,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Bar {
    day: String,
    value: f32,
    today: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct BriefLine {
    icon: LucideIcon,
    title: String,
    detail: String,
    hot: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct FlightLine {
    title: String,
    route: String,
    price: String,
    pick: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StageTile {
    pub icon: LucideIcon,
    pub title: String,
    pub time: Option<String>,
    pub value: String,
    pub detail: Option<String>,
    pub meter: Option<f32>,
    pub hot: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StageFlight {
    pub airline: String,
    pub price: String,
    pub depart: String,
    pub arrive: String,
    pub description: String,
    pub pick: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StageView {
    pub total: String,
    pub fraction: String,
    pub sub: String,
    pub stats: Vec<(String, String)>,
    pub days: Vec<(String, f32, bool)>,
    pub tiles: Vec<StageTile>,
    pub flights: Vec<StageFlight>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cards {
    pub stage: StageView,
    total: String,
    sub: String,
    bars: Vec<Bar>,
    reset: &'static str,
    codex: &'static str,
    brief: Vec<BriefLine>,
    flights: Vec<FlightLine>,
}

fn brief_icon(index: usize) -> LucideIcon {
    match index {
        0 => LucideIcon::TriangleAlert,
        1 => LucideIcon::Star,
        _ => LucideIcon::Activity,
    }
}

impl Cards {
    fn from_preview(data: PreviewData) -> Cards {
        let filled = !data.usage.is_empty();
        let (whole, fraction) = data.stage.usage.value.split_once('.').map_or(
            (data.stage.usage.value.as_str(), ""),
            |(whole, fraction)| (whole, fraction),
        );
        let stage = StageView {
            total: whole.to_owned(),
            fraction: if fraction.is_empty() {
                String::new()
            } else {
                format!(".{fraction}")
            },
            sub: data.stage.usage.sub.clone(),
            stats: data.stage.usage.stats.clone(),
            days: data
                .usage
                .iter()
                .map(|row| (row.d.clone(), row.v.unwrap_or(0.), row.today))
                .collect(),
            tiles: data
                .stage
                .brief
                .iter()
                .enumerate()
                .map(|(index, row)| StageTile {
                    icon: brief_icon(index),
                    title: row.title.clone(),
                    time: row.time.clone(),
                    value: row.value.clone(),
                    detail: row.sub.clone().filter(|sub| !sub.is_empty()),
                    meter: (index == 2).then_some(BRIEF_METER),
                    hot: index == 0,
                })
                .collect(),
            flights: data
                .flights
                .iter()
                .map(|row| StageFlight {
                    airline: row.airline.clone(),
                    price: row.price.clone(),
                    depart: row.depart.clone(),
                    arrive: row.arrive.clone(),
                    description: format!("{} · {TRAVEL_DATE}", row.desc),
                    pick: row.best.then(|| format!("{}’s pick", data.mini.name)),
                })
                .collect(),
        };
        Cards {
            stage,
            total: data
                .stage
                .usage
                .value
                .split('.')
                .next()
                .unwrap_or_default()
                .to_owned(),
            sub: data.stage.usage.sub,
            bars: data
                .usage
                .into_iter()
                .map(|row| Bar {
                    day: row.d,
                    value: row.v.unwrap_or(0.),
                    today: row.today,
                })
                .collect(),
            reset: if filled { RESET_TIME } else { "—" },
            codex: if filled { CODEX_SHARE } else { "—%" },
            brief: data
                .stage
                .brief
                .into_iter()
                .enumerate()
                .map(|(index, row)| BriefLine {
                    icon: brief_icon(index),
                    detail: row.sub.unwrap_or(row.value),
                    title: row.title,
                    hot: index == 0,
                })
                .collect(),
            flights: data
                .flights
                .into_iter()
                .map(|row| FlightLine {
                    title: format!("{} · {} · {TRAVEL_DATE}", row.airline, row.desc),
                    route: format!("{} → {}", row.depart, row.arrive),
                    price: format!("€{}", row.price),
                    pick: row.best.then(|| format!("{}’s pick", data.mini.name)),
                })
                .collect(),
        }
    }
}

pub fn load(scenario: &str) -> Result<Cards, String> {
    let mut previews: HashMap<String, Preview> = serde_json::from_str(PREVIEW_DATA)
        .map_err(|error| format!("preview card data could not be read: {error}"))?;
    let preview = previews.remove(scenario).ok_or_else(|| {
        format!("preview card data has no scenario {scenario}; regenerate packages/minibot/preview/preview-data.json")
    })?;
    Ok(Cards::from_preview(preview.data))
}

fn head(t: &MiniTokens, kind: CardKind, expand: Option<AnyElement>) -> impl IntoElement {
    div()
        .h(px(HEAD_HEIGHT))
        .mb(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(t.ink3)
                .text_step(SOURCE_SIZE)
                .font_weight(FontWeight(550.))
                .child(Icon::new(kind.icon(), px(SOURCE_ICON), t.ink3))
                .child(kind.title()),
        )
        .child(div().flex_1())
        .children(expand)
}

pub fn expand_button(
    t: &MiniTokens,
    kind: CardKind,
    open: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(gpui::SharedString::from(format!("card-open-{}", kind.id())))
        .debug_selector(move || format!("card-open-{}", kind.id()))
        .named(
            gpui::Role::Button,
            gpui::SharedString::from(format!("Expand {}", kind.title())),
        )
        .pressable(t)
        .size(px(HEAD_HEIGHT))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(t.sunk)
        .hover(|button| button.bg(t.sunk2))
        .cursor_pointer()
        .on_click(move |_, window, cx| open(window, cx))
        .child(Icon::new(LucideIcon::Maximize2, px(EXPAND_ICON), t.ink))
        .into_any_element()
}

fn pill(
    t: &MiniTokens,
    icon: Option<LucideIcon>,
    label: &'static str,
    value: &'static str,
) -> impl IntoElement {
    div()
        .h(px(PILL_HEIGHT))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded_full()
        .bg(t.sunk)
        .text_step(SOURCE_SIZE)
        .font_weight(FontWeight(550.))
        .text_color(t.ink2)
        .whitespace_nowrap()
        .children(icon.map(|icon| Icon::new(icon, px(PILL_ICON), t.ink2)))
        .child(label)
        .child(
            div()
                .text_color(t.ink)
                .font_weight(FontWeight(650.))
                .child(value),
        )
}

fn bar(t: &MiniTokens, bar: &Bar) -> impl IntoElement {
    let filled = bar.value > 0.;
    let height = if filled {
        (bar.value / BAR_FULL_PERCENT * BARS_HEIGHT).max(BAR_MIN)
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
                    .text_step(SMALL_SIZE)
                    .text_color(t.ink2)
                    .font_features(tabular_nums())
                    .child(format!("{}%", bar.value)),
            )
        })
        .child(
            div()
                .h(px(height))
                .rounded(t.r_xs)
                .bg(if filled { t.chart } else { t.chart2 })
                .when(filled && bar.today, |fill| fill.opacity(TODAY_OPACITY)),
        )
}

fn usage(t: &MiniTokens, cards: &Cards) -> impl IntoElement {
    div()
        .child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(16.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .font_features(tabular_nums())
                        .font_family(t.font_num)
                        .font_weight(t.num_weight)
                        .line_height(relative(BIG_LINE))
                        .child(
                            div()
                                .text_step(BIG_SIZE)
                                .letter_spacing(BIG_SIZE.tracking(BIG_TRACK_EM))
                                .child(cards.total.clone()),
                        )
                        .child(
                            div()
                                .text_step(BIG_SIZE.em(0.5))
                                .letter_spacing(BIG_SIZE.em(0.5).tracking(BIG_UNIT_TRACK_EM))
                                .text_color(t.ink3)
                                .child("%"),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_step(SUB_SIZE)
                        .text_color(t.ink2)
                        .child(cards.sub.clone()),
                ),
        )
        .child(
            div()
                .mt(px(32.))
                .mb(px(8.))
                .h(px(BARS_HEIGHT))
                .flex()
                .items_end()
                .gap(px(8.))
                .children(cards.bars.iter().map(|day| bar(t, day))),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .text_step(SMALL_SIZE)
                .text_color(t.ink3)
                .children(cards.bars.iter().map(|bar| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .justify_center()
                        .child(bar.day.clone())
                })),
        )
        .child(
            div()
                .mt(px(16.))
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(pill(t, Some(LucideIcon::RotateCw), "Reset", cards.reset))
                .child(pill(t, None, "Codex", cards.codex)),
        )
}

fn brief(t: &MiniTokens, cards: &Cards) -> impl IntoElement {
    div()
        .mt(px(4.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .children(cards.brief.iter().enumerate().map(|(index, line)| {
            let text = format!("{} · {}", line.title, line.detail);
            let bold = HighlightStyle {
                font_weight: Some(FontWeight(600.)),
                ..HighlightStyle::default()
            };
            div()
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(12.))
                .when(index > 0, |row| row.border_t_1().border_color(t.line))
                .child(
                    div()
                        .flex_none()
                        .size(px(BRIEF_ICON_BOX))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(t.r_xs)
                        .bg(if line.hot { t.attn } else { t.sunk })
                        .child(Icon::new(
                            line.icon,
                            px(BRIEF_ICON),
                            if line.hot { t.attn_ink } else { t.ink },
                        )),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        StyledText::new(text).with_highlights([(0..line.title.len(), bold)]),
                    ),
                )
        }))
}

fn flights(t: &MiniTokens, cards: &Cards) -> impl IntoElement {
    div()
        .mt(px(4.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .children(cards.flights.iter().map(|flight| {
            let best = flight.pick.is_some();
            div()
                .relative()
                .py(px(8.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(t.r_sm)
                .bg(if best {
                    t.accent.opacity(BEST_FILL)
                } else {
                    t.sunk
                })
                .when(best, |option| {
                    option.shadow(vec![BoxShadow {
                        color: t.accent.opacity(BEST_RING),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(BEST_RING_WIDTH),
                        inset: true,
                    }])
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_step(FLIGHT_TITLE_SIZE)
                                .font_weight(FontWeight(620.))
                                .child(flight.title.clone()),
                        )
                        .child(
                            div()
                                .text_step(SOURCE_SIZE)
                                .text_color(t.ink2)
                                .child(flight.route.clone()),
                        ),
                )
                .child(
                    div()
                        .font_family(t.font_num)
                        .font_weight(t.num_weight)
                        .text_step(PRICE_SIZE)
                        .letter_spacing(px(PRICE_SIZE.size() * PRICE_TRACK_EM))
                        .child(flight.price.clone()),
                )
        }))
}

fn css_card_shadow(t: &MiniTokens) -> Vec<BoxShadow> {
    if t.shadow.is_empty() {
        return Vec::new();
    }
    let mut shadow = vec![card_ring(t)];
    shadow.extend(t.shadow.iter().cloned());
    shadow
}

pub fn card(
    t: &MiniTokens,
    cards: &Cards,
    kind: CardKind,
    expand: Option<AnyElement>,
) -> AnyElement {
    let body = match kind {
        CardKind::Usage => usage(t, cards).into_any_element(),
        CardKind::Brief => brief(t, cards).into_any_element(),
        CardKind::Flights => flights(t, cards).into_any_element(),
    };
    div()
        .w_full()
        .max_w(px(CARD_WIDTH))
        .p(px(CARD_PAD))
        .rounded(t.r_lg)
        .bg(t.surface)
        .shadow(css_card_shadow(t))
        .text_color(t.ink)
        .text_step(BODY_SIZE)
        .line_height(relative(BODY_LINE))
        .child(head(t, kind, expand))
        .child(body)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::PREVIEW_SCENARIOS;

    #[test]
    fn every_preview_scenario_loads_from_the_checked_in_json() {
        for scenario in PREVIEW_SCENARIOS {
            load(scenario).unwrap_or_else(|error| panic!("{scenario}: {error}"));
        }
        let error = load("no-such-scenario").expect_err("unknown scenario");
        assert!(error.contains("no scenario no-such-scenario"), "{error}");
    }

    #[test]
    fn the_populated_cards_carry_what_the_desktop_previews_show() {
        let cards = load("populated").expect("populated");
        assert_eq!(cards.total, "64");
        assert_eq!(cards.sub, "of the weekly limit · resets Monday at 09:00");
        let bars: Vec<_> = cards
            .bars
            .iter()
            .map(|bar| (bar.day.as_str(), bar.value, bar.today))
            .collect();
        assert_eq!(
            bars,
            [
                ("Mon", 18., false),
                ("Tue", 21., false),
                ("Wed", 15., false),
                ("Thu", 10., true),
                ("Fri", 0., false),
                ("Sat", 0., false),
                ("Sun", 0., false),
            ]
        );
        assert_eq!((cards.reset, cards.codex), (RESET_TIME, CODEX_SHARE));
        assert_eq!(
            cards.brief[0],
            BriefLine {
                icon: LucideIcon::TriangleAlert,
                title: "Field Notes nightly build".into(),
                detail: "Notarization gave up after 10 minutes".into(),
                hot: true,
            }
        );
        assert_eq!(cards.brief[2].detail, "");
        assert_eq!(cards.brief[2].icon, LucideIcon::Activity);
        assert_eq!(
            cards.flights[0],
            FlightLine {
                title: "SAS · Direct · bag included · 14 Nov".into(),
                route: "08:40 → 11:05".into(),
                price: "€148".into(),
                pick: Some("Mini’s pick".into()),
            }
        );
        assert_eq!(cards.flights[1].pick, None);
    }

    #[test]
    fn a_night_card_has_no_ring_as_css_drops_a_shadow_list_holding_none() {
        let night = minicode_theme::minibot_tokens(minicode_theme::MiniMode::Night);
        assert!(css_card_shadow(&night).is_empty());
        let day = minicode_theme::minibot_tokens(minicode_theme::MiniMode::Day);
        assert_eq!(css_card_shadow(&day)[0], card_ring(&day));
        assert_eq!(css_card_shadow(&day)[1..], day.shadow[..]);
    }

    #[test]
    fn the_empty_scenario_shows_dashes_as_the_desktop_does() {
        let cards = load("empty").expect("empty");
        assert_eq!(cards.total, "—");
        assert!(cards.bars.is_empty() && cards.brief.is_empty() && cards.flights.is_empty());
        assert_eq!((cards.reset, cards.codex), ("—", "—%"));
    }
}
