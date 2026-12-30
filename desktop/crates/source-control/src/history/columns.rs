use std::ops::Range;
use std::time::Instant;

use gpui::{Context, Window, px};
use minicode_app_client::rules::git_rules::graph::GRAPH_ROW_PX;
use minicode_theme::MOTION;
use minicode_ui::motion::{self, CubicBezier, Rate};

use super::{HistoryGraph, SHARED_GRAPH_MAX};

pub(super) struct Drawn {
    pub(super) rows: Range<usize>,
    measured: bool,
}

#[derive(Default)]
pub(super) struct GraphColumn {
    from: f32,
    to: Option<f32>,
    since: Option<Instant>,
}

impl GraphColumn {
    fn width(&self, now: Instant) -> f32 {
        let Some(to) = self.to else {
            return 0.;
        };
        let Some(since) = self.since else {
            return to;
        };
        let [x1, y1, x2, y2] = MOTION.ease;
        let elapsed = now.saturating_duration_since(since).as_secs_f32();
        let eased = CubicBezier::new(x1, y1, x2, y2).at(elapsed / MOTION.base.as_secs_f32());
        self.from + (to - self.from) * eased
    }

    fn aim(&mut self, target: f32, now: Instant, still: bool) {
        match self.to {
            Some(to) if to == target => {}
            Some(_) if !still => {
                self.from = self.width(now);
                self.since = Some(now);
                self.to = Some(target);
            }
            _ => {
                self.to = Some(target);
                self.since = None;
            }
        }
        let finished = self
            .since
            .is_some_and(|since| now.saturating_duration_since(since) >= MOTION.base);
        if still || finished {
            self.since = None;
        }
    }

    fn moving(&self) -> bool {
        self.since.is_some()
    }
}

impl HistoryGraph {
    pub(super) fn drawn_rows(&self, window: &Window) -> Drawn {
        let handle = &self.scroll.0.borrow().base_handle;
        let measured = handle.bounds().size.height;
        let height = if measured > px(0.) {
            measured
        } else {
            window.viewport_size().height
        };
        let top = (-handle.offset().y).max(px(0.));
        let first = (top / px(GRAPH_ROW_PX)).floor() as usize;
        let last = ((top + height) / px(GRAPH_ROW_PX)).ceil() as usize;
        Drawn {
            rows: first..last,
            measured: measured > px(0.),
        }
    }

    pub(super) fn place_graph_column(
        &mut self,
        drawn: &Drawn,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.rows.len();
        let target = self.rows[drawn.rows.start.min(count)..drawn.rows.end.min(count)]
            .iter()
            .map(|row| row.graph.width)
            .fold(0., f32::max)
            .min(SHARED_GRAPH_MAX);
        if !drawn.measured {
            self.graph_width = target;
            return;
        }
        let now = cx.background_executor().now();
        self.graph_column
            .aim(target, now, motion::still(cx).is_some());
        if self.graph_column.moving() {
            let _moving = motion::request(Rate::Smooth, window, cx);
        }
        self.graph_width = self.graph_column.width(now);
    }
}
