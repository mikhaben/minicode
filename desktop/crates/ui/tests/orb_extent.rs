use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{Inks, OrbFamily, OrbState, Prims, prims};

const DRAWN_SIZES: [f64; 6] = [9., 14., 18., 20., 24., 34.];
const PERIOD: f64 = 10.;
const EVERY: f64 = 1. / 30.;
const INVISIBLE: f64 = 1. / 255.;
const STROKE_LEVELS: f64 = 32.;
const LEAST_SHARE_OF_THE_FRAME: f64 = 0.85;
const DOTS_V2_BRAID_AND_REWIND_MIN_SHARE: f64 = 0.82;
const RINGS_V2_MIN_SHARE: f64 = 0.79;
const RINGS_BRAID_MIN_SHARE: f64 = 0.73;
const LATTICE_V2_MIN_SHARE: f64 = 0.80;
const LATTICE_V2_STATES: [OrbState; 17] = [
    OrbState::Thinking,
    OrbState::Writing,
    OrbState::Reading,
    OrbState::Exploring,
    OrbState::Editing,
    OrbState::Running,
    OrbState::BackgroundCommand,
    OrbState::Web,
    OrbState::Tool,
    OrbState::Agents,
    OrbState::Background,
    OrbState::Compacting,
    OrbState::Updating,
    OrbState::Updated,
    OrbState::UpdateFailed,
    OrbState::Attention,
    OrbState::Sending,
];
const RINGS_V2_STATES: [OrbState; 15] = [
    OrbState::Thinking,
    OrbState::Writing,
    OrbState::Reading,
    OrbState::Exploring,
    OrbState::Editing,
    OrbState::BackgroundCommand,
    OrbState::Web,
    OrbState::Tool,
    OrbState::Agents,
    OrbState::Background,
    OrbState::Updating,
    OrbState::Attention,
    OrbState::Question,
    OrbState::Limit,
    OrbState::Idle,
];

#[derive(Clone, Copy)]
struct Reach {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Reach {
    fn none() -> Self {
        Self {
            left: f64::INFINITY,
            top: f64::INFINITY,
            right: f64::NEG_INFINITY,
            bottom: f64::NEG_INFINITY,
        }
    }

    fn take(&mut self, x: f64, y: f64, half: f64) {
        self.left = self.left.min(x - half);
        self.top = self.top.min(y - half);
        self.right = self.right.max(x + half);
        self.bottom = self.bottom.max(y + half);
    }

    fn widest(&self) -> f64 {
        (self.right - self.left).max(self.bottom - self.top).max(0.)
    }
}

fn reach_into(reach: &mut Reach, drawn: &Prims, unit: f64) {
    for dot in &drawn.dots {
        if f64::from(dot.ink.a) * dot.a >= INVISIBLE {
            reach.take(dot.x * unit, dot.y * unit, dot.r * unit);
        }
    }
    for stroke in &drawn.strokes {
        if (f64::from(stroke.ink.a) * stroke.a * STROKE_LEVELS).round() > 0. {
            let half = stroke.w * unit / 2.;
            reach.take(stroke.x1 * unit, stroke.y1 * unit, half);
            reach.take(stroke.x2 * unit, stroke.y2 * unit, half);
        }
    }
}

fn reach(family: OrbFamily, state: OrbState, slot: f64, inks: &Inks) -> Reach {
    let mut reach = Reach::none();
    let frames = (PERIOD / EVERY).round() as u32;
    for frame in 0..=frames {
        let t = f64::from(frame) * EVERY;
        let drawn = prims(family, state, slot, t, t, inks);
        reach_into(&mut reach, &drawn, slot / drawn.size);
    }
    reach
}

#[test]
fn every_state_of_every_family_reaches_across_its_frame_at_every_drawn_size() {
    let inks = Inks::from_theme(&derive_theme(&DEFAULT_APPEARANCE));
    let mut short = Vec::new();
    for family in OrbFamily::ALL {
        for state in OrbState::ALL {
            for slot in DRAWN_SIZES {
                let reach = reach(family, state, slot, &inks);
                let share = reach.widest() / slot;
                eprintln!(
                    "{family:?} {state:?} {slot}: share {share:.3}, left {:.2} top {:.2} right {:.2} bottom {:.2}",
                    reach.left, reach.top, reach.right, reach.bottom
                );
                let bar = if family == OrbFamily::Dots
                    && matches!(state, OrbState::Agents | OrbState::Retry)
                {
                    DOTS_V2_BRAID_AND_REWIND_MIN_SHARE
                } else if family == OrbFamily::Rings && state == OrbState::Agents {
                    RINGS_BRAID_MIN_SHARE
                } else if family == OrbFamily::Rings && RINGS_V2_STATES.contains(&state) {
                    RINGS_V2_MIN_SHARE
                } else if family == OrbFamily::Lattice && LATTICE_V2_STATES.contains(&state) {
                    LATTICE_V2_MIN_SHARE
                } else {
                    LEAST_SHARE_OF_THE_FRAME
                };
                if share < bar {
                    short.push(format!(
                        "{family:?} {state:?} at {slot} px reaches {share:.3} (bar {bar:.2})"
                    ));
                }
            }
        }
    }
    assert!(
        short.is_empty(),
        "these states stay inside {LEAST_SHARE_OF_THE_FRAME} of their frame over {PERIOD} s:\n{}",
        short.join("\n")
    );
}

const BACKGROUND_STATES: [OrbState; 2] = [OrbState::Background, OrbState::BackgroundCommand];
const ROW_AND_HEAD_SIZES: [f64; 2] = [14., 34.];
const LEAST_SHARE_OF_EACH_FRAME: f64 = 0.8;
const RINGS_GEARS_BG_COMMAND_MIN_SHARE: f64 = 0.72;

fn mean_share_of_each_frame(family: OrbFamily, state: OrbState, slot: f64, inks: &Inks) -> f64 {
    let frames = (PERIOD / EVERY).round() as u32;
    let total: f64 = (0..frames)
        .map(|frame| {
            let t = f64::from(frame) * EVERY;
            let drawn = prims(family, state, slot, t, t, inks);
            let mut reach = Reach::none();
            reach_into(&mut reach, &drawn, slot / drawn.size);
            let (wide, tall) = (reach.right - reach.left, reach.bottom - reach.top);
            (wide.max(0.) * tall.max(0.)).sqrt() / slot
        })
        .sum();
    total / f64::from(frames)
}

#[test]
fn background_states_fill_each_frame_like_the_working_states_in_every_family() {
    let inks = Inks::from_theme(&derive_theme(&DEFAULT_APPEARANCE));
    let mut small = Vec::new();
    for family in OrbFamily::ALL {
        for slot in ROW_AND_HEAD_SIZES {
            let working = mean_share_of_each_frame(family, OrbState::Working, slot, &inks);
            for state in BACKGROUND_STATES {
                let share = mean_share_of_each_frame(family, state, slot, &inks);
                eprintln!("{family:?} {state:?} {slot}: {share:.3} (Working {working:.3})");
                let bar = if (family == OrbFamily::Rings && state == OrbState::BackgroundCommand)
                    || family == OrbFamily::Lattice
                {
                    RINGS_GEARS_BG_COMMAND_MIN_SHARE
                } else {
                    LEAST_SHARE_OF_EACH_FRAME
                };
                if share < bar {
                    small.push(format!(
                        "{family:?} {state:?} at {slot} px fills {share:.3} of each frame (bar {bar:.2}); Working fills {working:.3}"
                    ));
                }
            }
        }
    }
    assert!(
        small.is_empty(),
        "background orbs draw smaller than {LEAST_SHARE_OF_EACH_FRAME} of their frame:\n{}",
        small.join("\n")
    );
}
