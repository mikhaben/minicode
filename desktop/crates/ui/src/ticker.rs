use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Div, ParentElement, Pixels, Styled, Window, div, prelude::*, relative,
};
use minicode_app_client::rules::held_ticker::{HeldTicker, WORK_TICK_MS};

use crate::motion::{self, CubicBezier, Rate};

#[derive(Clone, Debug, PartialEq)]
pub struct Ticked<T> {
    pub current: T,
    pub previous: Option<T>,
    pub slide: f32,
}

impl<T: Clone> Ticked<T> {
    pub fn still(value: &T) -> Ticked<T> {
        Ticked {
            current: value.clone(),
            previous: None,
            slide: 0.,
        }
    }
}

struct Ticking<T> {
    ticker: HeldTicker<T>,
    sequence: u64,
    moved_at_ms: i64,
}

impl<T: PartialEq> Ticking<T> {
    fn note_move(&mut self, now_ms: i64) {
        let sequence = self.ticker.frame().sequence;
        if sequence != self.sequence {
            self.sequence = sequence;
            self.moved_at_ms = now_ms;
        }
    }
}

pub struct Tickers<K, T> {
    tickers: HashMap<K, Ticking<T>>,
    held: fn(&T) -> bool,
    ease: CubicBezier,
    epoch: Instant,
}

impl<K: Eq + Hash + Clone, T: PartialEq + Clone> Tickers<K, T> {
    pub fn new(held: fn(&T) -> bool, ease: [f32; 4], cx: &App) -> Tickers<K, T> {
        Tickers {
            tickers: HashMap::new(),
            held,
            ease: CubicBezier::new(ease[0], ease[1], ease[2], ease[3]),
            epoch: cx.background_executor().now(),
        }
    }

    fn now_ms(&self, cx: &App) -> i64 {
        (cx.background_executor().now() - self.epoch).as_millis() as i64
    }

    pub fn show(&mut self, shown: impl IntoIterator<Item = (K, T)>, cx: &App) -> Option<Duration> {
        let now = self.now_ms(cx);
        let reduced = motion::still(cx).is_some();
        let shown: HashMap<K, T> = shown.into_iter().collect();
        self.tickers.retain(|key, _| shown.contains_key(key));
        let held = self.held;
        for (key, value) in shown {
            let ticking = self.tickers.entry(key).or_insert_with(|| Ticking {
                ticker: HeldTicker::new(value.clone(), held, now),
                sequence: 0,
                moved_at_ms: now,
            });
            ticking.ticker.push(value, reduced, now);
            ticking.note_move(now);
        }
        self.wait(now)
    }

    pub fn advance(&mut self, cx: &App) -> Option<Duration> {
        let now = self.now_ms(cx);
        for ticking in self.tickers.values_mut() {
            ticking.ticker.advance(now);
            ticking.note_move(now);
        }
        self.wait(now)
    }

    fn wait(&self, now_ms: i64) -> Option<Duration> {
        self.tickers
            .values()
            .filter_map(|ticking| ticking.ticker.next_deadline_ms())
            .min()
            .map(|due| Duration::from_millis((due - now_ms).max(0) as u64))
    }

    pub fn ticked(&self, key: &K, value: &T, window: &Window, cx: &mut App) -> Ticked<T> {
        let Some(ticking) = self.tickers.get(key) else {
            return Ticked::still(value);
        };
        let frame = ticking.ticker.frame();
        let elapsed = (self.now_ms(cx) - ticking.moved_at_ms) as f32;
        let slide = self.ease.at(elapsed / WORK_TICK_MS as f32);
        if frame.previous.is_some() && slide < 1. {
            let _still = motion::request(Rate::Smooth, window, cx);
        }
        Ticked {
            current: frame.current.clone(),
            previous: frame.previous.clone(),
            slide,
        }
    }
}

pub fn ticker<T>(
    ticked: &Ticked<T>,
    row_height: Pixels,
    line_height: f32,
    id: &str,
    row: impl Fn(&T, &str) -> AnyElement,
) -> Div {
    let line = |value: &T, which: &str| {
        let selector = format!("ticker-{which}-{id}");
        div()
            .debug_selector(move || selector.clone())
            .min_w_0()
            .h(row_height)
            .truncate()
            .child(row(value, which))
    };
    let moving = ticked.previous.as_ref();
    div()
        .min_w_0()
        .h(row_height)
        .overflow_hidden()
        .line_height(relative(line_height))
        .child(
            div()
                .relative()
                .when(moving.is_some(), |track| {
                    track.top(-row_height * ticked.slide)
                })
                .flex()
                .flex_col()
                .children(moving.map(|previous| line(previous, "previous")))
                .child(line(&ticked.current, "current")),
        )
}
