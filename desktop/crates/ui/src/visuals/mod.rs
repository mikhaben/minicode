mod chart;
mod donut;
mod drawing;
pub use drawing::release_cached_drawings;
mod frame;
mod numbers;
mod paint;
mod ranks;
mod scale;

use std::sync::Arc;

use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, Styled, Window,
    div, px,
};
use minicode_protocol::sessions::Block;
use minicode_protocol::visuals::{ChartType, Component, RowBlock, VisualBlock};
use minicode_theme::VisualInk;

pub const CHART_HEIGHT: f32 = 210.;
const BLOCK_GAP: f32 = 8.;
const ROW_GAP: f32 = 12.;
const MAX_DEPTH: usize = 4;

fn component(
    block: &Component,
    title: Option<&str>,
    in_row: bool,
    depth: usize,
    ink: &VisualInk,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    if depth >= MAX_DEPTH {
        return frame::plain_line("nested", ink);
    }
    match block {
        Component::Stats(stats) => numbers::stats(stats, in_row, ink),
        Component::Meters(meters) => {
            numbers::meters(meters, meters.title.as_deref().or(title), ink)
        }
        Component::Callout(callout) => numbers::callout(callout, ink),
        Component::Chart(chart) => {
            let title = chart.title.as_deref().or(title);
            match chart.chart {
                ChartType::Bar | ChartType::Line | ChartType::Area => {
                    chart::axis_chart(chart, title, ink)
                }
                ChartType::HorizontalBar => ranks::ranks(chart, title, ink, cx),
                ChartType::Donut => donut::donut(chart, title, ink),
                ChartType::Unknown => frame::plain_line("chart", ink),
            }
        }
        Component::Svg(svg) => {
            drawing::drawing(svg, svg.title.as_deref().or(title), ink, window, cx)
        }
        Component::Row(row) => self::row(row, depth + 1, ink, window, cx),
        Component::Unknown(unknown) => frame::plain_line(&unknown.kind, ink),
    }
}

fn row(row: &RowBlock, depth: usize, ink: &VisualInk, window: &Window, cx: &mut App) -> AnyElement {
    if row.blocks.is_empty() {
        return frame::frame(None, None, frame::empty("No data to show", 84., ink), ink)
            .into_any_element();
    }
    let columns = row.blocks.len().clamp(1, 2);
    let cells = row
        .blocks
        .iter()
        .map(|block| {
            div()
                .min_w_0()
                .child(component(block, None, columns > 1, depth, ink, window, cx))
                .into_any_element()
        })
        .collect::<Vec<_>>();
    div()
        .grid()
        .grid_cols(columns as u16)
        .gap(px(ROW_GAP))
        .children(cells)
        .into_any_element()
}

#[derive(IntoElement)]
pub struct Visual {
    block: Arc<Block>,
    ink: VisualInk,
}

impl Visual {
    pub fn of(block: &Arc<Block>, ink: VisualInk) -> Option<Visual> {
        matches!(block.as_ref(), Block::Visual(_)).then(|| Visual {
            block: block.clone(),
            ink,
        })
    }
}

impl RenderOnce for Visual {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        match self.block.as_ref() {
            Block::Visual(shown) => visual(shown, &self.ink, window, cx),
            _ => div().into_any_element(),
        }
    }
}

fn visual(visual: &VisualBlock, ink: &VisualInk, window: &Window, cx: &mut App) -> AnyElement {
    let titled = (visual.blocks.len() == 1).then_some(visual.title.as_str());
    let children = visual
        .blocks
        .iter()
        .map(|block| component(block, titled, false, 0, ink, window, cx))
        .collect::<Vec<_>>();
    let selector = format!("visual-{}", visual.id);
    div()
        .debug_selector(move || selector)
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(BLOCK_GAP))
        .children(children)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{Context, ListAlignment, ListState, Render, Window, div, list, px};
    use minicode_protocol::sessions::Block;
    use minicode_protocol::visuals::{
        CalloutBlock, CalloutTone, ChartBlock, ChartType, Component, Meter, MetersBlock,
        ReferenceLine, RowBlock, Series, StatTile, StatsBlock, SvgBlock, Trend, VisualBlock,
    };
    use minicode_theme::{DEFAULT_APPEARANCE, VisualInk, derive_theme};

    use super::*;

    struct Sheet {
        width: f32,
        state: ListState,
        block: Arc<Block>,
        ink: VisualInk,
    }

    impl Render for Sheet {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let block = self.block.clone();
            let ink = self.ink;
            div()
                .w(px(self.width))
                .h(px(4000.))
                .flex()
                .flex_col()
                .child(
                    list(self.state.clone(), move |ix, _, _| match ix {
                        0 => div()
                            .debug_selector(|| "stress-visual".into())
                            .w_full()
                            .child(Visual::of(&block, ink).expect("stress visual block"))
                            .into_any_element(),
                        _ => div()
                            .debug_selector(|| "stress-after".into())
                            .w_full()
                            .h(px(20.))
                            .child("After")
                            .into_any_element(),
                    })
                    .size_full(),
                )
        }
    }

    #[gpui::test]
    fn broken_and_extreme_visual_parameters_stay_contained_across_widths(
        cx: &mut gpui::TestAppContext,
    ) {
        let deep = Component::Row(RowBlock {
            blocks: vec![Component::Row(RowBlock {
                blocks: vec![Component::Row(RowBlock {
                    blocks: vec![Component::Row(RowBlock {
                        blocks: vec![Component::Row(RowBlock {
                            blocks: vec![Component::Callout(CalloutBlock {
                                tone: CalloutTone::Note,
                                text: "too deep".into(),
                            })],
                        })],
                    })],
                })],
            })],
        });
        let block = Arc::new(Block::Visual(VisualBlock {
            id: "stress".into(),
            title: "Stress suite".into(),
            revision: 1,
            blocks: vec![
                Component::Stats(StatsBlock { tiles: Vec::new() }),
                Component::Stats(StatsBlock {
                    tiles: (0..4)
                        .map(|index| StatTile {
                            label: format!("Very long stat label {index} next to sparkline"),
                            value: "123,456,789 ms".into(),
                            color: None,
                            delta: Some("+999% vs last quarter baseline measurement".into()),
                            trend: Some(Trend::Up),
                            up_is_good: Some(false),
                            spark: vec![f64::NAN, 1., f64::INFINITY, 3., 2.],
                            spark_color: None,
                        })
                        .collect(),
                }),
                Component::Meters(MetersBlock {
                    title: Some("Empty meters".into()),
                    meters: Vec::new(),
                }),
                Component::Meters(MetersBlock {
                    title: Some("Broken meters".into()),
                    meters: vec![Meter {
                        label: "Overlong meter label for narrow layout".into(),
                        value: f64::NAN,
                        max: -5.,
                        text: Some(
                            "extremely long custom meter reading text that must truncate".into(),
                        ),
                        mark: Some(f64::INFINITY),
                        color: None,
                    }],
                }),
                Component::Chart(ChartBlock {
                    chart: ChartType::Bar,
                    title: Some("Crowded grouped bars with reference".into()),
                    labels: vec![
                        "Passing PR CI".into(),
                        "Cancelled PR CI".into(),
                        "Failing PR CI".into(),
                        "Atlas nightly".into(),
                    ],
                    series: (0..8)
                        .map(|index| Series {
                            name: format!("Series {index} with long name"),
                            values: vec![
                                f64::NAN,
                                f64::INFINITY,
                                -4.,
                                (index as f64 + 1.) * 50_000.,
                            ],
                            color: None,
                            slice_colors: Vec::new(),
                        })
                        .collect(),
                    stacked: None,
                    unit: Some("ms".into()),
                    reference: Some(ReferenceLine {
                        value: 150_000.,
                        label: "Very long reference line label for narrow cards".into(),
                    }),
                }),
                Component::Chart(ChartBlock {
                    chart: ChartType::Bar,
                    title: Some("Stacked with zero bottom and top".into()),
                    labels: vec!["A".into(), "B".into()],
                    series: vec![
                        Series {
                            name: "ZeroBottom".into(),
                            values: vec![0., 2.],
                            color: None,
                            slice_colors: Vec::new(),
                        },
                        Series {
                            name: "Mid".into(),
                            values: vec![5., 0.],
                            color: None,
                            slice_colors: Vec::new(),
                        },
                        Series {
                            name: "ZeroTop".into(),
                            values: vec![0., 0.],
                            color: None,
                            slice_colors: Vec::new(),
                        },
                    ],
                    stacked: Some(true),
                    unit: None,
                    reference: None,
                }),
                Component::Chart(ChartBlock {
                    chart: ChartType::HorizontalBar,
                    title: Some("Multi-series unstacked ranks".into()),
                    labels: vec!["one::very::long::symbol::path".into(), "two".into()],
                    series: vec![
                        Series {
                            name: "S1".into(),
                            values: vec![125_500., f64::NAN],
                            color: None,
                            slice_colors: Vec::new(),
                        },
                        Series {
                            name: "S2".into(),
                            values: vec![80_000., 12.],
                            color: None,
                            slice_colors: Vec::new(),
                        },
                        Series {
                            name: "S3".into(),
                            values: vec![40_000., 24.],
                            color: None,
                            slice_colors: Vec::new(),
                        },
                    ],
                    stacked: Some(false),
                    unit: Some("req/s".into()),
                    reference: None,
                }),
                Component::Chart(ChartBlock {
                    chart: ChartType::Donut,
                    title: Some("Tiny slice and long unit".into()),
                    labels: vec![
                        "Tiny slice under inner gap".into(),
                        "Dominant slice with long description".into(),
                        "NaN slice".into(),
                    ],
                    series: vec![Series {
                        name: "Total requests".into(),
                        values: vec![1., 10_000., f64::NAN],
                        color: None,
                        slice_colors: Vec::new(),
                    }],
                    stacked: None,
                    unit: Some("requests".into()),
                    reference: None,
                }),
                Component::Svg(SvgBlock {
                    title: Some("Broken SVG".into()),
                    svg: "<svg><broken".into(),
                }),
                Component::Row(RowBlock { blocks: Vec::new() }),
                deep,
            ],
        }));
        let ink = VisualInk::of(&derive_theme(&DEFAULT_APPEARANCE));
        for width in [840., 360., 220.] {
            let block = block.clone();
            let (_, cx) = cx.add_window_view(move |_, _| Sheet {
                width,
                state: ListState::new(2, ListAlignment::Top, px(200.)),
                block,
                ink,
            });
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let visual = cx.debug_bounds("stress-visual").expect("stress visual");
            let after = cx.debug_bounds("stress-after").expect("following row");
            assert!(
                visual.size.width <= px(width + 1.),
                "width={width}: visual width {:?} overflowed container",
                visual.size.width
            );
            assert!(
                after.origin.y >= visual.bottom(),
                "width={width}: following row {:?} overlapped visual bottom {:?}",
                after.origin.y,
                visual.bottom()
            );
        }
    }
}
