use super::*;

const FOLD_EASE: CubicBezier = CubicBezier::new(0.22, 1., 0.36, 1.);
const STEP_ENTRANCE_MS: f32 = 480.;
const STEP_ENTRANCE_MIN_MS: f32 = 160.;
const STEP_QUEUE_CALM_MS: f32 = 960.;
const STEP_QUEUE_MS: f32 = 2000.;
const STEP_SLOT_SHARE: f32 = 0.4;
const STEP_ROW_FROM: f32 = 0.5;
const STEP_RISE: f32 = 10.;
const STEP_ROW_EASE: CubicBezier = CubicBezier::new(0.16, 1., 0.3, 1.);
const STEP_SPINE_FROM: f32 = 0.15;
const STEP_SPINE_SHARE: f32 = 0.15;
const STEP_SPINE_EASE: CubicBezier = CubicBezier::new(0.42, 0., 0.58, 1.);
const STEP_BRANCH_FROM: f32 = 0.3;
const STEP_BRANCH_SHARE: f32 = 0.2;
const STEP_BRANCH_EASE: CubicBezier = CubicBezier::new(0., 0., 0.58, 1.);
const STEP_TAIL_SHARE: f32 = 0.3;
const STEP_TAIL_EASE: CubicBezier = CubicBezier::new(0.42, 0., 1., 1.);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rail {
    pub spine: f32,
    pub branch: f32,
    pub tail: f32,
}

impl Rail {
    pub const WHOLE: Rail = Rail {
        spine: 1.,
        branch: 1.,
        tail: 1.,
    };
}

pub struct Beat {
    pub height: f32,
    pub opacity: f32,
    pub rise: f32,
    pub rail: Rail,
}

fn share(t: f32, from: f32, length: f32) -> f32 {
    ((t - from) / length).clamp(0., 1.)
}

pub trait Paced {
    fn beat(&self, now: Instant) -> Beat;
    fn at_rest(&self) -> Beat;
    fn moving(&self, now: Instant) -> bool;
    fn natural(&self) -> &Cell<Option<Pixels>>;
}

#[derive(Clone)]
pub struct StepArrival {
    start: Instant,
    pace: Duration,
    natural: Rc<Cell<Option<Pixels>>>,
}

impl StepArrival {
    fn elapsed(&self, now: Instant) -> Option<f32> {
        (now >= self.start)
            .then(|| now.duration_since(self.start).as_secs_f32() / self.pace.as_secs_f32())
    }

    fn beat(&self, now: Instant) -> Beat {
        let Some(t) = self.elapsed(now) else {
            return Beat {
                height: 0.,
                opacity: 0.,
                rise: STEP_RISE,
                rail: Rail {
                    spine: 0.,
                    branch: 0.,
                    tail: 1.,
                },
            };
        };
        let row = STEP_ROW_EASE.at(share(t, STEP_ROW_FROM, 1. - STEP_ROW_FROM));
        Beat {
            height: FOLD_EASE.at(share(t, 0., STEP_SLOT_SHARE)),
            opacity: row,
            rise: STEP_RISE * (1. - row),
            rail: Rail {
                spine: STEP_SPINE_EASE.at(share(t, STEP_SPINE_FROM, STEP_SPINE_SHARE)),
                branch: STEP_BRANCH_EASE.at(share(t, STEP_BRANCH_FROM, STEP_BRANCH_SHARE)),
                tail: 1.,
            },
        }
    }

    fn tail_below(&self, now: Instant) -> f32 {
        self.elapsed(now)
            .map_or(0., |t| STEP_TAIL_EASE.at(share(t, 0., STEP_TAIL_SHARE)))
    }

    fn moving(&self, now: Instant) -> bool {
        now < self.start + self.pace
    }
}

pub struct Entering {
    own: Option<StepArrival>,
    next: Option<StepArrival>,
    natural: Rc<Cell<Option<Pixels>>>,
}

impl Entering {
    pub(super) fn new(own: Option<StepArrival>, next: Option<StepArrival>) -> Entering {
        let natural = own
            .as_ref()
            .map_or_else(Rc::default, |own| own.natural.clone());
        Entering { own, next, natural }
    }
}

impl Paced for Entering {
    fn beat(&self, now: Instant) -> Beat {
        let mut beat = self.own.as_ref().map_or_else(
            || Beat {
                height: 1.,
                opacity: 1.,
                rise: 0.,
                rail: Rail::WHOLE,
            },
            |own| own.beat(now),
        );
        beat.rail.tail = self.next.as_ref().map_or(1., |next| next.tail_below(now));
        beat
    }

    fn at_rest(&self) -> Beat {
        Beat {
            height: 1.,
            opacity: 1.,
            rise: 0.,
            rail: Rail::WHOLE,
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.own.as_ref().is_some_and(|own| own.moving(now))
            || self.next.as_ref().is_some_and(|next| next.moving(now))
    }

    fn natural(&self) -> &Cell<Option<Pixels>> {
        &self.natural
    }
}

#[derive(Default)]
pub struct Arrivals {
    groups: HashSet<String>,
    seen: HashSet<String>,
    next: HashMap<String, Instant>,
    steps: HashMap<String, StepArrival>,
}

impl Arrivals {
    pub fn arrive(
        &mut self,
        phase: &ActivityPhase,
        watching: bool,
        now: Instant,
    ) -> Vec<Option<StepArrival>> {
        let known_group = !self.groups.insert(phase.id.clone());
        phase
            .steps
            .iter()
            .map(|step| {
                let id = step.id();
                if let Some(arrival) = self.steps.get(id) {
                    return Some(arrival.clone());
                }
                let landed = self.seen.insert(id.to_owned());
                (watching && known_group && landed).then(|| {
                    let arrival = self.queue(&phase.id, now);
                    self.steps.insert(id.to_owned(), arrival.clone());
                    arrival
                })
            })
            .collect()
    }

    fn queue(&mut self, group: &str, now: Instant) -> StepArrival {
        let start = self.next.get(group).copied().unwrap_or(now).max(now);
        let wait = start.duration_since(now).as_secs_f32() * 1000.;
        let backlog = (STEP_QUEUE_MS - wait) / (STEP_QUEUE_MS - STEP_QUEUE_CALM_MS);
        let pace = Duration::from_millis(
            (STEP_ENTRANCE_MS * backlog.min(1.))
                .max(STEP_ENTRANCE_MIN_MS)
                .round() as u64,
        );
        self.next.insert(group.to_owned(), start + pace);
        StepArrival {
            start,
            pace,
            natural: Rc::default(),
        }
    }
}

type Build = Box<dyn FnOnce(&Beat) -> AnyElement>;

pub struct Reveal {
    paced: Box<dyn Paced>,
    build: Option<Build>,
    child: Option<AnyElement>,
    moving: bool,
}

impl Reveal {
    pub fn new(
        paced: impl Paced + 'static,
        build: impl FnOnce(&Beat) -> AnyElement + 'static,
    ) -> Reveal {
        Reveal {
            paced: Box::new(paced),
            build: Some(Box::new(build)),
            child: None,
            moving: false,
        }
    }
}

impl IntoElement for Reveal {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Reveal {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, LayoutId) {
        let now = cx.background_executor().now();
        let still = motion::still(cx).is_some();
        self.moving = !still && self.paced.moving(now);
        let beat = if self.moving {
            self.paced.beat(now)
        } else {
            self.paced.at_rest()
        };
        let build = self.build.take().expect("a reveal lays out once");
        let mut child = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .min_w_0()
            .child(build(&beat))
            .into_any_element();
        let child_layout = child.request_layout(window, cx);
        self.child = Some(child);
        let mut style = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Style::default()
        };
        style.min_size.width = px(0.).into();
        if beat.height < 1. {
            let natural = self.paced.natural().get().unwrap_or_default();
            style.size.height = (natural * beat.height).into();
            style.overflow = point(Overflow::Hidden, Overflow::Hidden);
        }
        (
            window.request_layout(style, [child_layout], cx),
            child_layout,
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child_layout: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let natural = window.layout_bounds(*child_layout).size.height;
        self.paced.natural().set(Some(natural));
        if self.moving {
            window.request_animation_frame();
        }
        if let Some(child) = &mut self.child {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                child.prepaint(window, cx)
            });
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut LayoutId,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                child.paint(window, cx)
            });
        }
    }
}

#[cfg(test)]
mod tests;
