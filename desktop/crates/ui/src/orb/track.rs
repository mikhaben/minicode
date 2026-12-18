use std::cell::{Ref, RefCell, RefMut};
use std::mem;
use std::rc::Rc;

use super::morph::{MORPH, Matches, lerp_into, match_prims};
use super::pen::{Nib, Pen, Prims, clamp01, ease};
use super::{Inks, OrbFamily, OrbMotion, OrbState, OrbTier, TUNED_MIN, TaskMark, draw_into};
use crate::motion::CubicBezier;

pub const HOLD: f64 = 1.4;
pub const DONE_LOOP: f64 = 2.6;
pub const STILL_T: f64 = 1.3;
pub const SETTLED_AGE: f64 = 5.;
pub const RESIZE: f64 = 0.34;
pub const TRACKS_STARTED: &str = "orb tracks started";
pub const UPDATED_GREEN: f64 = 1.5;
pub const UPDATED_GRAYING: f64 = 0.6;
pub const UPDATE_FAILED_HOLD: f64 = 1.2;
pub const VANISHING: f64 = 0.4;
pub const UPDATED_GONE: f64 = UPDATED_GREEN + UPDATED_GRAYING + VANISHING;
pub const UPDATE_FAILED_GONE: f64 = UPDATE_FAILED_HOLD + VANISHING;
const TASK_END_SETTLE: f64 = 1.2;
const RESIZE_EASE: CubicBezier = CubicBezier::new(0.2, 0.8, 0.2, 1.);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub state: OrbState,
    pub task: Option<TaskMark>,
    pub family: OrbFamily,
    pub tier: OrbTier,
    pub slot: f64,
    pub rest: Option<f64>,
    pub then_idle: bool,
    pub looping_done: bool,
    pub vanish: bool,
    pub still: bool,
}

impl Request {
    pub fn motion(&self) -> OrbMotion {
        match self.task {
            Some(mark) => mark.motion(),
            None => OrbMotion::State(self.state),
        }
    }

    fn holds_done(&self) -> bool {
        self.task.is_none() && self.then_idle && self.state == OrbState::Done
    }

    fn side_of(&self, motion: OrbMotion) -> f64 {
        match (motion, self.rest) {
            (OrbMotion::State(OrbState::Idle), Some(rest)) => rest,
            _ => self.slot,
        }
    }
}

enum Source {
    Drawn(Prims),
    Motion {
        motion: OrbMotion,
        family: OrbFamily,
        tier: OrbTier,
        side: f64,
        at: f64,
    },
}

struct Morph {
    source: Source,
    start: f64,
    matches: Option<Matches>,
}

struct Resize {
    from: f64,
    start: f64,
}

pub struct Track {
    requested: OrbMotion,
    motion: OrbMotion,
    family: OrbFamily,
    tier: OrbTier,
    at: f64,
    morph: Option<Morph>,
    side: f64,
    resize: Option<Resize>,
    shown: f64,
    slot: f64,
    framed: f64,
    pen: Pen,
    last: Prims,
    target: Prims,
    source: Prims,
    order: Vec<usize>,
}

impl Track {
    pub fn new(request: &Request, now: f64) -> Self {
        gpui::frame_stats::count(TRACKS_STARTED);
        let motion = request.motion();
        Self {
            requested: motion,
            motion,
            family: request.family,
            tier: request.tier,
            at: if request.holds_done() {
                now
            } else {
                now - SETTLED_AGE
            },
            morph: None,
            side: request.side_of(motion),
            resize: None,
            shown: request.side_of(motion),
            slot: request.slot,
            framed: now,
            pen: Pen::new(Nib::Soft, TUNED_MIN),
            last: Prims::default(),
            target: Prims::default(),
            source: Prims::default(),
            order: Vec::new(),
        }
    }

    pub fn state(&self) -> OrbState {
        self.motion.state().unwrap_or(OrbState::Idle)
    }

    pub fn motion(&self) -> OrbMotion {
        self.motion
    }

    pub fn tier(&self) -> OrbTier {
        self.tier
    }

    pub fn morphing(&self) -> bool {
        self.morph.is_some()
    }

    pub fn resting(&self, request: &Request) -> bool {
        self.motion == OrbMotion::State(OrbState::Idle)
            && request.motion() == OrbMotion::State(OrbState::Idle)
            && request.family == self.family
            && request.tier == self.tier
            && self.morph.is_none()
            && self.resize.is_none()
    }

    pub fn is_static(&self, request: &Request, now: f64) -> bool {
        let asked = request.motion();
        if self.motion != asked
            || self.family != request.family
            || self.tier != request.tier
            || self.morph.is_some()
            || self.resize.is_some()
            || request.then_idle
            || request.looping_done
            || request.vanish
        {
            return false;
        }
        match self.motion {
            OrbMotion::TodoPending => true,
            OrbMotion::State(OrbState::Done | OrbState::Error) if request.task.is_some() => {
                now - self.at > TASK_END_SETTLE
            }
            _ => false,
        }
    }

    pub fn shown(&self) -> f64 {
        self.shown
    }

    pub fn holding(&self, request: &Request, now: f64) -> bool {
        request.holds_done()
            && (self.requested != request.motion()
                || (self.motion == OrbMotion::State(OrbState::Done) && now - self.at <= HOLD))
    }

    pub(super) fn drawn(&mut self) -> (&Prims, &mut Vec<usize>) {
        (&self.last, &mut self.order)
    }

    fn begin(&mut self, to: OrbMotion, family: OrbFamily, tier: OrbTier, now: f64, still: bool) {
        self.morph = (!still).then(|| Morph {
            source: if self.morph.is_some() {
                Source::Drawn(mem::take(&mut self.last))
            } else {
                Source::Motion {
                    motion: self.motion,
                    family: self.family,
                    tier: self.tier,
                    side: self.side,
                    at: self.at,
                }
            },
            start: now,
            matches: None,
        });
        self.motion = to;
        self.family = family;
        self.tier = tier;
        self.at = now;
    }

    pub fn frame(&mut self, request: &Request, now: f64, inks: &Inks) -> &Prims {
        let snap = request.still || now - self.framed > MORPH;
        self.framed = now;
        let asked = request.motion();
        if asked != self.requested
            && asked == self.motion
            && request.family == self.family
            && request.tier == self.tier
        {
            self.requested = asked;
        } else if asked != self.requested
            || request.family != self.family
            || request.tier != self.tier
        {
            let to = if asked != self.requested {
                asked
            } else {
                self.motion
            };
            self.requested = asked;
            self.begin(to, request.family, request.tier, now, snap);
        } else if request.holds_done() && self.motion == asked && now - self.at > HOLD {
            self.begin(
                OrbMotion::State(OrbState::Idle),
                request.family,
                request.tier,
                now,
                snap,
            );
        }
        if request.looping_done && self.motion == self.requested {
            self.at += ((now - self.at) / DONE_LOOP).floor() * DONE_LOOP;
        }
        let t = if request.still { STILL_T } else { now };
        let age = if request.still {
            SETTLED_AGE
        } else {
            now - self.at
        };
        if snap {
            self.morph = None;
        }
        let ended = ended(inks, self.motion, now - self.at, request.vanish);
        let inks = &ended;
        self.settle_side(request, now, snap);
        if let Some(morph) = &mut self.morph {
            let f = (now - morph.start) / MORPH;
            if f < 1. {
                draw_into(
                    &mut self.pen,
                    &mut self.target,
                    (self.family, self.motion, self.tier),
                    self.side,
                    (t, age),
                    inks,
                );
                let from = match &morph.source {
                    Source::Drawn(drawn) => drawn,
                    Source::Motion {
                        motion,
                        family,
                        tier,
                        side,
                        at,
                    } => {
                        draw_into(
                            &mut self.pen,
                            &mut self.source,
                            (*family, *motion, *tier),
                            *side,
                            (t, now - at),
                            inks,
                        );
                        &self.source
                    }
                };
                let target = &self.target;
                let matches = morph
                    .matches
                    .get_or_insert_with(|| match_prims(from, target));
                lerp_into(from, target, matches, f, inks.active, &mut self.last);
                return &self.last;
            }
            self.morph = None;
        }
        draw_into(
            &mut self.pen,
            &mut self.last,
            (self.family, self.motion, self.tier),
            self.side,
            (t, age),
            inks,
        );
        &self.last
    }

    fn settle_side(&mut self, request: &Request, now: f64, snap: bool) {
        let side = request.side_of(self.motion);
        if side != self.side {
            self.resize = Some(Resize {
                from: self.shown,
                start: now,
            });
            self.side = side;
        }
        if snap || request.slot != self.slot {
            self.resize = None;
        }
        self.slot = request.slot;
        self.shown = match &self.resize {
            Some(resize) if now - resize.start < RESIZE => {
                let eased = f64::from(RESIZE_EASE.at(((now - resize.start) / RESIZE) as f32));
                resize.from + (side - resize.from) * eased
            }
            _ => {
                self.resize = None;
                side
            }
        };
    }
}

fn ended(inks: &Inks, motion: OrbMotion, age: f64, vanish: bool) -> Inks {
    let kept = |from: f64| {
        if vanish {
            1. - ease(clamp01((age - from) / VANISHING))
        } else {
            1.
        }
    };
    match motion {
        OrbMotion::State(OrbState::Updated) => {
            let gray = ease(clamp01((age - UPDATED_GREEN) / UPDATED_GRAYING));
            let fade = kept(UPDATED_GREEN + UPDATED_GRAYING);
            inks.with_ending(gray, fade)
        }
        OrbMotion::State(OrbState::UpdateFailed) => inks.with_ending(0., kept(UPDATE_FAILED_HOLD)),
        _ => *inks,
    }
}

#[derive(Clone, Default)]
pub struct OrbTrack(Rc<RefCell<Option<Track>>>);

impl OrbTrack {
    pub(super) fn peek(&self) -> Ref<'_, Option<Track>> {
        self.0.borrow()
    }

    pub(super) fn started(&self, request: &Request, now: f64) -> RefMut<'_, Track> {
        RefMut::map(self.0.borrow_mut(), |track| {
            track.get_or_insert_with(|| Track::new(request, now))
        })
    }
}
