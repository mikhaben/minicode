use std::time::{Duration, Instant};

use gpui::{App, Bounds, Pixels, px};
use minicode_app_client::rules::appearance_prefs::{
    TRANSCRIPT_LAYOUT_DEFAULT, TranscriptLayout, parse_transcript_layout,
};
use minicode_theme::MOTION;
use minicode_ui::motion::CubicBezier;

use crate::settings::appearance::{Preferences, TasksPlacement, tasks_placement};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatPrefs {
    pub layout: TranscriptLayout,
    pub anchor: bool,
    pub tasks: TasksPlacement,
}

impl Default for ChatPrefs {
    fn default() -> Self {
        Self {
            layout: TRANSCRIPT_LAYOUT_DEFAULT,
            anchor: true,
            tasks: TasksPlacement::Docked,
        }
    }
}

impl ChatPrefs {
    pub fn read(cx: &App) -> Self {
        cx.try_global::<Preferences>()
            .map_or_else(Self::default, |prefs| Self {
                layout: parse_transcript_layout(Some(&prefs.transcript_layout)),
                anchor: prefs.transcript_anchor,
                tasks: tasks_placement(cx),
            })
    }
}

pub const PROMPT_RISE: Duration = Duration::from_millis(560);
pub const PROMPT_FADE: Duration = Duration::from_millis(480);
pub const PROMPT_REVEAL: Duration = Duration::from_millis(320);
pub const PROMPT_RISE_FROM: f32 = 0.3;
pub const PROMPT_REVEAL_LIFT: f32 = 10.;
const FADE_EASE: CubicBezier = CubicBezier::new(0., 0., 0.58, 1.);

#[derive(Clone, Debug, PartialEq)]
pub struct PromptRise {
    pub prompt: String,
    pub started: Instant,
    pub from: Option<Pixels>,
    seen: Option<Pixels>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RisingPrompt {
    pub prompt: String,
    pub frame: RiseFrame,
    pub from: Pixels,
}

pub fn rise_distance(viewport: Bounds<Pixels>, row_top: Pixels) -> Pixels {
    viewport.top() + viewport.size.height * PROMPT_RISE_FROM - row_top
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiseFrame {
    pub travel: f32,
    pub prompt_opacity: f32,
    pub rest_opacity: f32,
    pub rest_lift: f32,
}

pub fn rise_frame(elapsed: Duration) -> Option<RiseFrame> {
    if elapsed >= PROMPT_RISE + PROMPT_REVEAL {
        return None;
    }
    let [x1, y1, x2, y2] = MOTION.ease;
    let ease = CubicBezier::new(x1, y1, x2, y2);
    let progress = |elapsed: Duration, span: Duration| elapsed.as_secs_f32() / span.as_secs_f32();
    let risen = ease.at(progress(elapsed, PROMPT_RISE));
    let revealed = elapsed
        .checked_sub(PROMPT_RISE)
        .map_or(0., |since| ease.at(progress(since, PROMPT_REVEAL)));
    Some(RiseFrame {
        travel: 1. - risen,
        prompt_opacity: FADE_EASE.at(progress(elapsed, PROMPT_FADE)),
        rest_opacity: revealed,
        rest_lift: PROMPT_REVEAL_LIFT * (1. - revealed),
    })
}

#[derive(Default)]
pub struct PromptAnchor {
    seen: Option<Option<String>>,
    on: bool,
    rise: Option<PromptRise>,
}

impl PromptAnchor {
    pub fn sync(&mut self, last_user: Option<&str>, busy: bool, first_prompt: bool, now: Instant) {
        let fresh = match &self.seen {
            None => {
                self.on = busy;
                busy && first_prompt
            }
            Some(seen) if seen.as_deref() != last_user && last_user.is_some() => {
                self.on = true;
                true
            }
            Some(_) => false,
        };
        if fresh {
            self.rise = last_user.map(|prompt| PromptRise {
                prompt: prompt.to_owned(),
                started: now,
                from: None,
                seen: None,
            });
        }
        self.seen = Some(last_user.map(str::to_owned));
    }

    pub fn on(&self) -> bool {
        self.on
    }

    pub fn rise(&self) -> Option<&PromptRise> {
        self.rise.as_ref()
    }

    pub fn measure(&mut self, distance: Option<Pixels>) {
        let Some(rise) = &mut self.rise else {
            return;
        };
        if rise.from.is_some() {
            return;
        }
        let settled = distance.filter(|distance| rise.seen == Some(*distance));
        rise.seen = distance;
        match settled {
            Some(distance) if distance <= px(1.) => self.rise = None,
            Some(distance) => rise.from = Some(distance),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_session_opens_unanchored_until_its_next_prompt() {
        let t0 = Instant::now();
        let mut anchor = PromptAnchor::default();
        anchor.sync(Some("u1"), false, false, t0);
        assert!(!anchor.on());
        anchor.sync(Some("u1"), false, false, t0);
        assert!(!anchor.on());
        assert_eq!(anchor.rise(), None, "an old prompt never replays its rise");
        anchor.sync(Some("u2"), true, false, t0 + Duration::from_secs(4));
        assert!(anchor.on());
        assert_eq!(
            anchor.rise(),
            Some(&PromptRise {
                prompt: "u2".to_owned(),
                started: t0 + Duration::from_secs(4),
                from: None,
                seen: None,
            })
        );
        anchor.sync(Some("u2"), false, false, t0 + Duration::from_secs(5));
        assert!(anchor.on());
        assert_eq!(
            anchor.rise().map(|rise| rise.started),
            Some(t0 + Duration::from_secs(4))
        );
    }

    #[test]
    fn a_session_opened_while_it_works_anchors_its_last_prompt() {
        let mut anchor = PromptAnchor::default();
        anchor.sync(Some("u1"), true, false, Instant::now());
        assert!(anchor.on());
        assert_eq!(
            anchor.rise(),
            None,
            "opening a session mid-turn rises only its first prompt"
        );
        let mut first = PromptAnchor::default();
        first.sync(Some("u1"), true, true, Instant::now());
        assert!(first.rise().is_some());
    }

    #[test]
    fn a_rising_prompt_lands_before_the_rest_of_its_turn_fades_in() {
        let start = rise_frame(Duration::ZERO).expect("a frame");
        assert_eq!(start.travel, 1.);
        assert_eq!(start.prompt_opacity, 0.);
        let rising = rise_frame(PROMPT_RISE / 2).expect("a frame");
        assert!(rising.travel > 0. && rising.travel < 1.);
        assert_eq!(rising.rest_opacity, 0., "the turn waits for its prompt");
        let landed = rise_frame(PROMPT_RISE).expect("a frame");
        assert_eq!(landed.travel, 0.);
        assert_eq!(landed.rest_lift, PROMPT_REVEAL_LIFT);
        let revealing = rise_frame(PROMPT_RISE + PROMPT_REVEAL / 2).expect("a frame");
        assert!(revealing.rest_opacity > 0. && revealing.rest_opacity < 1.);
        assert_eq!(rise_frame(PROMPT_RISE + PROMPT_REVEAL), None);
    }

    #[test]
    fn the_rise_starts_where_react_measures_it_and_skips_a_row_already_above_that_point() {
        let viewport = Bounds {
            origin: gpui::point(px(0.), px(40.)),
            size: gpui::size(px(800.), px(600.)),
        };
        assert_eq!(rise_distance(viewport, px(60.)), px(160.));
        let mut anchor = PromptAnchor::default();
        anchor.sync(Some("u1"), true, true, Instant::now());
        anchor.measure(None);
        anchor.measure(Some(rise_distance(viewport, px(700.))));
        anchor.measure(Some(rise_distance(viewport, px(60.))));
        assert_eq!(
            anchor.rise().and_then(|rise| rise.from),
            None,
            "a row still moving into its anchor is not measured yet"
        );
        anchor.measure(Some(rise_distance(viewport, px(60.))));
        anchor.measure(Some(px(500.)));
        assert_eq!(
            anchor.rise().and_then(|rise| rise.from),
            Some(px(160.)),
            "the distance is taken once, when the row has settled"
        );
        let mut low = PromptAnchor::default();
        low.sync(Some("u1"), true, true, Instant::now());
        low.measure(Some(rise_distance(viewport, px(300.))));
        low.measure(Some(rise_distance(viewport, px(300.))));
        assert_eq!(
            low.rise(),
            None,
            "a row below the start point does not rise"
        );
    }
}
