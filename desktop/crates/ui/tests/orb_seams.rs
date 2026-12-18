use gpui::Rgba;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{
    DONE_LOOP, Inks, OrbFamily, OrbState, OrbTier, Prims, Request, Track, prims,
};

const SIZES: [f64; 2] = [14., 34.];
const FRAME: f64 = 1. / 60.;
const START: f64 = 10.;
const LOOPS: f64 = 3.;
const FINER: u32 = 8;
const LOOKED_AT_FROM: f64 = 1.;
const MOST_FINE_STEP: f64 = 1.;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Dot,
    Stroke,
}

struct Mark {
    kind: Kind,
    ends: [[f64; 2]; 2],
    width: f64,
    seen: f64,
}

fn level(ground: Rgba, full: Rgba, drawn: Rgba) -> f64 {
    let channels = |c: Rgba| [c.r, c.g, c.b];
    let (from, to, at) = (channels(ground), channels(full), channels(drawn));
    let widest = (0..3)
        .max_by(|&a, &b| (to[a] - from[a]).abs().total_cmp(&(to[b] - from[b]).abs()))
        .unwrap_or(0);
    f64::from((at[widest] - from[widest]) / (to[widest] - from[widest])).clamp(0., 1.)
}

fn marks(drawn: &Prims, ground: Rgba, full: Rgba) -> Vec<Mark> {
    let dots = drawn.dots.iter().map(|d| Mark {
        kind: Kind::Dot,
        ends: [[d.x, d.y]; 2],
        width: 2. * d.r,
        seen: d.a * level(ground, full, d.ink),
    });
    let strokes = drawn.strokes.iter().map(|s| Mark {
        kind: Kind::Stroke,
        ends: [[s.x1, s.y1], [s.x2, s.y2]],
        width: s.w,
        seen: s.a * level(ground, full, s.ink),
    });
    dots.chain(strokes).collect()
}

fn apart(p: [f64; 2], q: [f64; 2]) -> f64 {
    (p[0] - q[0]).hypot(p[1] - q[1])
}

fn change(p: &Mark, q: &Mark, side: f64) -> f64 {
    let [p1, p2] = p.ends;
    let [q1, q2] = q.ends;
    let moved = apart(p1, q1)
        .max(apart(p2, q2))
        .min(apart(p1, q2).max(apart(p2, q1)));
    moved + (p.width - q.width).abs() + (p.seen - q.seen).abs() * side
}

fn unmatched(from: &[Mark], to: &[Mark], side: f64) -> f64 {
    to.iter()
        .map(|q| {
            from.iter()
                .filter(|p| p.kind == q.kind)
                .map(|p| change(p, q, side))
                .fold(q.seen * side, f64::min)
        })
        .fold(0., f64::max)
}

fn step(a: &[Mark], b: &[Mark], side: f64) -> f64 {
    unmatched(a, b, side).max(unmatched(b, a, side))
}

struct Case {
    family: OrbFamily,
    state: OrbState,
    side: f64,
    looping: bool,
}

struct Seen {
    largest: f64,
    finest: f64,
    jumps: Vec<(f64, f64, f64)>,
}

fn largest_fine_step(
    request: &Request,
    from: f64,
    side: f64,
    inks: &Inks,
    full: Rgba,
    steps: u32,
) -> f64 {
    let mut track = Track::new(request, START);
    let mut at = |k: u32| {
        let now = from + f64::from(k) * FRAME / f64::from(steps);
        marks(track.frame(request, now, inks), inks.ground, full)
    };
    let mut last = at(0);
    (1..=steps)
        .map(|k| {
            let drawn = at(k);
            let moved = step(&last, &drawn, side);
            last = drawn;
            moved
        })
        .fold(0., f64::max)
}

fn play(case: &Case, inks: &Inks) -> Seen {
    let request = Request {
        state: case.state,
        task: None,
        family: case.family,
        tier: OrbTier::Auto,
        slot: case.side,
        rest: None,
        then_idle: false,
        looping_done: case.looping,
        vanish: false,
        still: false,
    };
    let full = inks.of(case.state);
    let mut track = Track::new(&request, START);
    let frames = (LOOPS * DONE_LOOP / FRAME).ceil() as u32;
    let mut last = marks(track.frame(&request, START, inks), inks.ground, full);
    let mut seen = Seen {
        largest: 0.,
        finest: 0.,
        jumps: Vec::new(),
    };
    for frame in 1..=frames {
        let now = START + f64::from(frame) * FRAME;
        let drawn = marks(track.frame(&request, now, inks), inks.ground, full);
        let moved = step(&last, &drawn, case.side);
        seen.largest = seen.largest.max(moved);
        if moved > LOOKED_AT_FROM {
            let fine = largest_fine_step(&request, now - FRAME, case.side, inks, full, FINER);
            if fine > MOST_FINE_STEP {
                let finer = if fine < moved * 0.9 {
                    largest_fine_step(&request, now - FRAME, case.side, inks, full, FINER * 4)
                } else {
                    fine
                };
                if finer > MOST_FINE_STEP {
                    seen.jumps.push((now - START, moved, finer));
                } else {
                    seen.finest = seen.finest.max(finer);
                }
            } else {
                seen.finest = seen.finest.max(fine);
            }
        }
        last = drawn;
    }
    seen
}

fn cases(family: OrbFamily) -> Vec<Case> {
    let mut cases = Vec::new();
    for side in SIZES {
        for state in OrbState::ALL {
            cases.push(Case {
                family,
                state,
                side,
                looping: false,
            });
        }
        if matches!(family, OrbFamily::Rings | OrbFamily::Lattice) {
            cases.push(Case {
                family,
                state: OrbState::Done,
                side,
                looping: true,
            });
        }
    }
    cases
}

fn moves_without_a_jump(family: OrbFamily) {
    let inks = Inks::from_theme(&derive_theme(&DEFAULT_APPEARANCE));
    let mut failures = Vec::new();
    let mut largest = (0., String::new());
    let mut finest = (0., String::new());
    for case in cases(family) {
        let seen = play(&case, &inks);
        let name = format!(
            "{:?} {:?}{} at {} px",
            case.family,
            case.state,
            if case.looping { " looping" } else { "" },
            case.side
        );
        if seen.jumps.is_empty() && seen.largest > largest.0 {
            largest = (seen.largest, name.clone());
        }
        if seen.finest > finest.0 {
            finest = (seen.finest, name.clone());
        }
        for (at, moved, fine) in seen.jumps {
            failures.push(format!(
                "{name} jumps {moved:.2} pt in the frame ending {at:.3} s and still {fine:.2} pt at 480 fps"
            ));
        }
    }
    eprintln!(
        "{family:?}: largest smooth step {:.3} pt at 60 fps ({}), {:.3} pt at 480 fps ({})",
        largest.0, largest.1, finest.0, finest.1
    );
    assert!(
        failures.is_empty(),
        "a step that stays above {MOST_FINE_STEP} pt at 480 fps is a jump: smooth motion measured at most 0.772 pt there (Dots Done's spin start at 34 px), the smallest jump 1.41 pt (a Dots Sending dot vanishing at 14 px)\n{}",
        failures.join("\n")
    );
}

#[test]
fn every_dots_state_moves_without_a_jump_frame_to_frame_across_its_loops() {
    moves_without_a_jump(OrbFamily::Dots);
}

#[test]
fn every_rings_state_moves_without_a_jump_frame_to_frame_across_its_loops() {
    moves_without_a_jump(OrbFamily::Rings);
}

#[test]
fn every_lattice_state_moves_without_a_jump_frame_to_frame_across_its_loops() {
    moves_without_a_jump(OrbFamily::Lattice);
}

#[test]
fn a_looping_done_that_is_opened_mid_loop_plays_on_from_its_pose() {
    let inks = Inks::from_theme(&derive_theme(&DEFAULT_APPEARANCE));
    for family in [OrbFamily::Dots, OrbFamily::Rings, OrbFamily::Lattice] {
        let looping = Request {
            state: OrbState::Done,
            task: None,
            family,
            tier: OrbTier::Auto,
            slot: 34.,
            rest: None,
            then_idle: false,
            looping_done: true,
            vanish: false,
            still: false,
        };
        let opened = Request {
            then_idle: true,
            looping_done: false,
            ..looping
        };
        let full = inks.of(OrbState::Done);
        let mid_loop = START + 0.7;
        let mut kept = Track::new(&looping, START);
        let mut shown = Track::new(&looping, START);
        kept.frame(&looping, mid_loop, &inks);
        shown.frame(&looping, mid_loop, &inks);
        let looped = marks(
            kept.frame(&looping, mid_loop + FRAME, &inks),
            inks.ground,
            full,
        );
        let opened = marks(
            shown.frame(&opened, mid_loop + FRAME, &inks),
            inks.ground,
            full,
        );
        let apart = step(&looped, &opened, 34.);
        assert!(
            apart < 1e-9,
            "{family:?}: opened mid-loop, Done draws {apart:.2} pt away from the pose its loop reached"
        );
    }
}

#[test]
fn every_done_loop_ends_in_the_pose_it_starts_from() {
    let inks = Inks::from_theme(&derive_theme(&DEFAULT_APPEARANCE));
    let full = inks.of(OrbState::Done);
    for family in [OrbFamily::Rings, OrbFamily::Lattice] {
        for side in SIZES {
            for t in [0., 1.3, 4.9] {
                let pose = |age| {
                    marks(
                        &prims(family, OrbState::Done, side, t, age, &inks),
                        inks.ground,
                        full,
                    )
                };
                let apart = step(&pose(0.), &pose(DONE_LOOP), side);
                assert!(
                    apart < 1e-9,
                    "{family:?} at {side} px, t {t}: Done ends its loop {apart:.2e} pt from where it starts"
                );
            }
        }
    }
}
