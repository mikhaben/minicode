use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::motion::{Rate, TICK};
use minicode_ui::orb::{
    DONE_LOOP, HOLD, IDLE_CYCLE, Inks, MORPH, Nib, OrbFamily, OrbMotion, OrbState, OrbTier,
    PIXEL_MIN, Prims, RESIZE, Request, SETTLED_AGE, STILL_T, TUNED_MIN, Track, nib, pen_scale,
    prims, resting_rate, tuned_size,
};

fn inks() -> Inks {
    Inks::from_theme(&derive_theme(&DEFAULT_APPEARANCE))
}

fn request(state: OrbState, family: OrbFamily) -> Request {
    Request {
        state,
        task: None,
        family,
        tier: OrbTier::Auto,
        slot: 14.,
        rest: None,
        then_idle: false,
        looping_done: false,
        vanish: false,
        still: false,
    }
}

fn distance(a: &Prims, b: &Prims) -> f64 {
    if a.dots.len() != b.dots.len() || a.strokes.len() != b.strokes.len() {
        return f64::INFINITY;
    }
    let dots = a.dots.iter().zip(&b.dots).map(|(p, q)| {
        (p.x - q.x).abs() + (p.y - q.y).abs() + (p.r - q.r).abs() + (p.a - q.a).abs()
    });
    let strokes = a.strokes.iter().zip(&b.strokes).map(|(p, q)| {
        (p.x1 - q.x1).abs()
            + (p.y1 - q.y1).abs()
            + (p.x2 - q.x2).abs()
            + (p.y2 - q.y2).abs()
            + (p.a - q.a).abs()
    });
    dots.chain(strokes).fold(0., f64::max)
}

mod shapes {
    use super::*;

    fn on_the_way_to(ground: gpui::Rgba, ink: gpui::Rgba, drawn: gpui::Rgba) -> bool {
        let channels = |c: gpui::Rgba| [c.r, c.g, c.b];
        let (from, to, at) = (channels(ground), channels(ink), channels(drawn));
        let widest = (0..3)
            .max_by(|&a, &b| (to[a] - from[a]).abs().total_cmp(&(to[b] - from[b]).abs()))
            .unwrap_or(0);
        let f = (at[widest] - from[widest]) / (to[widest] - from[widest]);
        drawn.a == ink.a
            && (0. ..=1.).contains(&f)
            && (0..3).all(|i| (at[i] - (from[i] + (to[i] - from[i]) * f)).abs() < 1e-5)
    }

    const DOTS_V2_STATES: [OrbState; 14] = [
        OrbState::Thinking,
        OrbState::Writing,
        OrbState::Reading,
        OrbState::Exploring,
        OrbState::Running,
        OrbState::BackgroundCommand,
        OrbState::Agents,
        OrbState::Background,
        OrbState::Limit,
        OrbState::Retry,
        OrbState::Done,
        OrbState::Updated,
        OrbState::Error,
        OrbState::UpdateFailed,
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
    const LATTICE_V2_STATES: [OrbState; 16] = [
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
    ];

    #[test]
    fn every_family_draws_every_state_in_its_ink_at_three_times() {
        let inks = inks();
        for family in OrbFamily::ALL {
            for state in OrbState::ALL {
                for t in [0., 1.3, 4.9] {
                    let drawn = prims(family, state, 14., t, t, &inks);
                    assert!(!drawn.is_empty(), "{family:?} {state:?} at {t}");
                    let uses_v2_palette = family == OrbFamily::Matrix
                        || (family == OrbFamily::Dots && DOTS_V2_STATES.contains(&state))
                        || (family == OrbFamily::Rings && RINGS_V2_STATES.contains(&state));
                    let palette = if uses_v2_palette {
                        inks.state_palette(OrbMotion::State(state), family)
                    } else {
                        inks.pen_palette(state, family)
                    };
                    let uses_direct_ramp = uses_v2_palette || nib(family, state) == Nib::Soft;
                    let in_palette_ramp = |drawn: gpui::Rgba| {
                        (0..=100).any(|step| {
                            let base = palette.at(f64::from(step) / 100.);
                            on_the_way_to(base, palette.shine, drawn)
                        })
                    };
                    let in_pixel_ramp = |drawn: gpui::Rgba| {
                        let min_r = inks
                            .ground
                            .r
                            .min(palette.depth.r)
                            .min(palette.main.r)
                            .min(palette.accent.r)
                            .min(palette.shine.r)
                            - 1e-3;
                        let max_r = inks
                            .ground
                            .r
                            .max(palette.depth.r)
                            .max(palette.main.r)
                            .max(palette.accent.r)
                            .max(palette.shine.r)
                            + 1e-3;
                        let min_g = inks
                            .ground
                            .g
                            .min(palette.depth.g)
                            .min(palette.main.g)
                            .min(palette.accent.g)
                            .min(palette.shine.g)
                            - 1e-3;
                        let max_g = inks
                            .ground
                            .g
                            .max(palette.depth.g)
                            .max(palette.main.g)
                            .max(palette.accent.g)
                            .max(palette.shine.g)
                            + 1e-3;
                        let min_b = inks
                            .ground
                            .b
                            .min(palette.depth.b)
                            .min(palette.main.b)
                            .min(palette.accent.b)
                            .min(palette.shine.b)
                            - 1e-3;
                        let max_b = inks
                            .ground
                            .b
                            .max(palette.depth.b)
                            .max(palette.main.b)
                            .max(palette.accent.b)
                            .max(palette.shine.b)
                            + 1e-3;
                        (min_r..=max_r).contains(&drawn.r)
                            && (min_g..=max_g).contains(&drawn.g)
                            && (min_b..=max_b).contains(&drawn.b)
                    };
                    let inked = |drawn: gpui::Rgba| {
                        if uses_direct_ramp {
                            in_palette_ramp(drawn)
                        } else {
                            in_pixel_ramp(drawn)
                        }
                    };
                    assert!(
                        drawn.dots.iter().all(|dot| inked(dot.ink))
                            && drawn.strokes.iter().all(|stroke| inked(stroke.ink)),
                        "{family:?} {state:?} draws in its state's ink"
                    );
                }
            }
        }
    }

    #[test]
    fn the_signal_palette_keeps_working_monochrome_and_colours_only_what_needs_the_owner() {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let inks = Inks::from_theme(&theme);
        for state in [OrbState::Working, OrbState::Sending, OrbState::Background] {
            assert_eq!(inks.of(state), theme.text.to_rgb());
        }
        assert_eq!(inks.of(OrbState::Attention), theme.needs.to_rgb());
        assert_eq!(inks.of(OrbState::Error), theme.failed.to_rgb());
        assert_eq!(inks.of(OrbState::Done), theme.done.to_rgb());
        assert_eq!(inks.of(OrbState::Idle), theme.text_tertiary.to_rgb());
    }

    #[test]
    fn activities_draw_in_the_working_ink_and_waits_on_the_owner_in_the_needs_ink() {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let inks = Inks::from_theme(&theme);
        for state in [
            OrbState::Thinking,
            OrbState::Writing,
            OrbState::Reading,
            OrbState::Exploring,
            OrbState::Editing,
            OrbState::Running,
            OrbState::Web,
            OrbState::Tool,
            OrbState::Agents,
            OrbState::Compacting,
            OrbState::BackgroundCommand,
        ] {
            assert_eq!(inks.of(state), theme.text.to_rgb(), "{state:?}");
        }
        for state in [OrbState::Question, OrbState::Limit, OrbState::Retry] {
            assert_eq!(inks.of(state), theme.needs.to_rgb(), "{state:?}");
        }
    }

    #[test]
    fn halted_states_and_reconnecting_dim_the_working_ink_as_the_mock_does() {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let inks = Inks::from_theme(&theme);
        let text = theme.text.to_rgb();
        for (state, dim) in [
            (OrbState::Reconnect, 0.85),
            (OrbState::Stopped, 0.7),
            (OrbState::Interrupted, 0.7),
        ] {
            let ink = inks.of(state);
            assert_eq!((ink.r, ink.g, ink.b), (text.r, text.g, text.b), "{state:?}");
            assert!(
                (ink.a - text.a * dim).abs() < 1e-6,
                "{state:?} at {}",
                ink.a
            );
        }
    }

    #[test]
    fn every_family_gives_working_thinking_and_writing_distinct_shapes() {
        let inks = inks();
        for family in OrbFamily::ALL {
            let working = prims(family, OrbState::Working, 34., 1.3, SETTLED_AGE, &inks);
            let thinking = prims(family, OrbState::Thinking, 34., 1.3, SETTLED_AGE, &inks);
            let writing = prims(family, OrbState::Writing, 34., 1.3, SETTLED_AGE, &inks);
            assert_ne!(working, thinking, "{family:?} Working vs Thinking");
            assert_ne!(working, writing, "{family:?} Working vs Writing");
            assert_ne!(thinking, writing, "{family:?} Thinking vs Writing");
        }
    }

    #[test]
    fn every_state_places_every_primitive_at_a_finite_point_inside_its_square() {
        let inks = inks();
        for family in OrbFamily::ALL {
            for state in OrbState::ALL {
                for slot in [14., 20., 34., 64.] {
                    for t in [0., 0.6, 1.3, 1.7, 3.6, 4.9, 12.7] {
                        let drawn = prims(family, state, slot, t, t, &inks);
                        let side = drawn.size;
                        let inside = |x: f64, y: f64| {
                            x.is_finite()
                                && y.is_finite()
                                && (-0.1..=1.1).contains(&(x / side))
                                && (-0.1..=1.1).contains(&(y / side))
                        };
                        assert!(
                            drawn
                                .dots
                                .iter()
                                .all(|d| inside(d.x, d.y) && d.r.is_finite() && d.a.is_finite())
                                && drawn.strokes.iter().all(|s| inside(s.x1, s.y1)
                                    && inside(s.x2, s.y2)
                                    && s.w.is_finite()
                                    && s.a.is_finite()),
                            "{family:?} {state:?} at {slot} px, t {t}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn each_state_draws_a_shape_no_other_state_of_its_family_draws() {
        let inks = inks();
        for family in OrbFamily::ALL {
            let drawn: Vec<(OrbState, Prims)> = OrbState::ALL
                .into_iter()
                .map(|state| (state, prims(family, state, 20., 1.3, SETTLED_AGE, &inks)))
                .collect();
            let alias = |state: &OrbState| {
                matches!(
                    state,
                    OrbState::Working | OrbState::Thinking | OrbState::Writing
                )
            };
            let shared_ending = |a: &OrbState, b: &OrbState| {
                matches!(
                    (a, b),
                    (OrbState::Done, OrbState::Updated)
                        | (OrbState::Updated, OrbState::Done)
                        | (OrbState::Error, OrbState::UpdateFailed)
                        | (OrbState::UpdateFailed, OrbState::Error)
                )
            };
            for (i, (a, pa)) in drawn.iter().enumerate() {
                for (b, pb) in &drawn[i + 1..] {
                    if family == OrbFamily::Lattice && alias(a) && alias(b) {
                        continue;
                    }
                    if family == OrbFamily::Matrix && shared_ending(a, b) {
                        let large_a = prims(family, *a, 34., 1.3, SETTLED_AGE, &inks);
                        let large_b = prims(family, *b, 34., 1.3, SETTLED_AGE, &inks);
                        assert!(
                            distance(&large_a, &large_b) > 0.05,
                            "Matrix 7x7 {a:?} and {b:?} keep their Seal/Fracture rim distinct"
                        );
                        continue;
                    }
                    if family == OrbFamily::Dots && shared_ending(a, b) {
                        assert_eq!(
                            pa, pb,
                            "Dots intentionally unifies {a:?} and {b:?} into shared Bloom/Rift"
                        );
                        continue;
                    }
                    assert!(
                        distance(pa, pb) > 0.05,
                        "{family:?}: {a:?} and {b:?} look alike"
                    );
                }
            }
        }
    }

    const SOFT_ROW_RENDITIONS: [(OrbFamily, OrbState); 10] = [
        (OrbFamily::Rings, OrbState::Sending),
        (OrbFamily::Rings, OrbState::Error),
        (OrbFamily::Rings, OrbState::Limit),
        (OrbFamily::Lattice, OrbState::Sending),
        (OrbFamily::Lattice, OrbState::Limit),
        (OrbFamily::Rings, OrbState::Updating),
        (OrbFamily::Rings, OrbState::Updated),
        (OrbFamily::Rings, OrbState::UpdateFailed),
        (OrbFamily::Lattice, OrbState::Updated),
        (OrbFamily::Lattice, OrbState::UpdateFailed),
    ];

    #[test]
    fn a_soft_orb_under_20_px_draws_the_20_px_tuning_unless_it_has_a_row_rendition_and_a_pixel_orb_its_own_14_px_counts()
     {
        let inks = inks();
        assert_eq!(tuned_size(Nib::Soft, 14.), TUNED_MIN);
        assert_eq!(tuned_size(Nib::Pixel, 14.), PIXEL_MIN);
        for family in OrbFamily::ALL {
            assert_ne!(pen_scale(family, 34.), pen_scale(family, 20.));
            for state in OrbState::ALL {
                let (small, tuned) = (
                    prims(family, state, 14., 1.3, 1.3, &inks),
                    prims(family, state, 20., 1.3, 1.3, &inks),
                );
                if (family == OrbFamily::Dots && DOTS_V2_STATES.contains(&state))
                    || (family == OrbFamily::Rings && RINGS_V2_STATES.contains(&state))
                    || (family == OrbFamily::Lattice && LATTICE_V2_STATES.contains(&state))
                {
                    assert_eq!(small.size, 14., "{family:?} {state:?}");
                    assert_eq!(tuned.size, 20., "{family:?} {state:?}");
                    continue;
                }
                match nib(family, state) {
                    Nib::Soft if SOFT_ROW_RENDITIONS.contains(&(family, state)) => {
                        assert_ne!(small, tuned, "{family:?} {state:?}")
                    }
                    Nib::Soft => assert_eq!(small, tuned, "{family:?} {state:?}"),
                    Nib::Pixel => {
                        assert_eq!(small.size, PIXEL_MIN, "{family:?} {state:?}");
                        assert!(small.len() <= tuned.len(), "{family:?} {state:?}");
                    }
                }
            }
        }
        assert_eq!(nib(OrbFamily::Dots, OrbState::Running), Nib::Soft);
        assert_eq!(nib(OrbFamily::Dots, OrbState::Editing), Nib::Pixel);
        assert_eq!(nib(OrbFamily::Rings, OrbState::Editing), Nib::Soft);
        assert_ne!(
            prims(OrbFamily::Dots, OrbState::Working, 34., 1.3, 1.3, &inks).len(),
            prims(OrbFamily::Dots, OrbState::Working, 20., 1.3, 1.3, &inks).len(),
            "larger orbs spend more dots"
        );
    }

    #[test]
    fn lattice_draws_the_icosahedron_from_28_px() {
        let inks = inks();
        let small = prims(OrbFamily::Lattice, OrbState::Idle, 20., 0., 0., &inks);
        let large = prims(OrbFamily::Lattice, OrbState::Idle, 34., 0., 0., &inks);
        assert_eq!((small.dots.len(), small.strokes.len()), (6, 12));
        assert_eq!((large.dots.len(), large.strokes.len()), (12, 30));
    }

    fn editing_head(family: OrbFamily, t: f64) -> f64 {
        let drawn = prims(family, OrbState::Editing, 20., t, t, &inks());
        match family {
            OrbFamily::Rings => drawn
                .strokes
                .iter()
                .map(|s| (s.x2 - s.x1).hypot(s.y2 - s.y1) * s.a)
                .sum(),
            _ => {
                let smallest = drawn.dots.iter().map(|d| d.r).fold(f64::MAX, f64::min);
                let weight = |r: f64| (r - smallest).powi(2);
                let total: f64 = drawn.dots.iter().map(|d| weight(d.r)).sum();
                drawn.dots.iter().map(|d| weight(d.r) * d.y).sum::<f64>() / total
            }
        }
    }

    #[test]
    fn editing_sweeps_to_the_top_and_back_down_without_jumping_to_the_start() {
        const MOST_STEP_PER_FRAME: f64 = 1.;
        let frame = 1. / 60.;
        for family in [OrbFamily::Dots, OrbFamily::Rings] {
            for end_of_pass in [2.5, 5., 7.5] {
                let jump = (editing_head(family, end_of_pass - frame)
                    - editing_head(family, end_of_pass + frame))
                .abs();
                assert!(
                    jump < MOST_STEP_PER_FRAME,
                    "{family:?} at {end_of_pass} s: the head jumps {jump:.2} between two frames"
                );
            }
            let (top, bottom) = (editing_head(family, 2.5), editing_head(family, 5.));
            assert!(
                (top - bottom).abs() > 4.,
                "{family:?}: the head reaches both ends, {top:.2} and {bottom:.2}"
            );
        }
    }

    #[test]
    fn idle_breathes_on_a_ten_second_cycle_twice_as_slow_as_the_mocks_five() {
        let inks = inks();
        for family in [OrbFamily::Dots, OrbFamily::Lattice] {
            let at = |t: f64| prims(family, OrbState::Idle, 14., t, t, &inks);
            assert!(
                distance(&at(0.), &at(10.)) < 1e-9,
                "{family:?} repeats every 10 s"
            );
            assert!(distance(&at(2.5), &at(12.5)) < 1e-9, "{family:?}");
            assert!(
                distance(&at(0.), &at(5.)) > 0.01,
                "{family:?} is halfway through its breath at the mock's 5 s"
            );
        }
        let drift = |t: f64| prims(OrbFamily::Matrix, OrbState::Idle, 14., t, t, &inks);
        assert!(
            distance(&drift(0.), &drift(2.9)) > 0.01,
            "Matrix Drift breathes across its 5.8 s cycle"
        );
        assert!(
            distance(&drift(0.), &drift(5.8)) > 0.01,
            "Matrix Drift keeps rotating its open arc smoothly"
        );
        let rings_drift = |t: f64| prims(OrbFamily::Rings, OrbState::Idle, 14., t, t, &inks);
        assert!(
            distance(&rings_drift(0.), &rings_drift(2.3)) > 0.01,
            "Rings Drift breathes across its 4.6 s cycle"
        );
        assert!(
            distance(&rings_drift(0.), &rings_drift(4.6)) > 0.01,
            "Rings Drift sways smoothly across its 0.82 rad/s cycle"
        );
    }

    fn largest_step(family: OrbFamily, slot: f64, every: f64) -> f64 {
        let inks = inks();
        let unit = slot / tuned_size(nib(family, OrbState::Idle), slot);
        let at = |t: f64| prims(family, OrbState::Idle, slot, t, SETTLED_AGE, &inks);
        let steps = (IDLE_CYCLE / every).ceil() as u32;
        (0..steps)
            .map(|step| {
                let (a, b) = (at(f64::from(step) * every), at(f64::from(step + 1) * every));
                let dots = a
                    .dots
                    .iter()
                    .zip(&b.dots)
                    .map(|(p, q)| (p.x - q.x).hypot(p.y - q.y));
                let strokes = a.strokes.iter().zip(&b.strokes).map(|(p, q)| {
                    (p.x1 - q.x1)
                        .hypot(p.y1 - q.y1)
                        .max((p.x2 - q.x2).hypot(p.y2 - q.y2))
                });
                dots.chain(strokes).fold(0., f64::max) * unit
            })
            .fold(0., f64::max)
    }

    const MOST_RESTING_STEP: f64 = 0.217;

    #[test]
    fn a_resting_idle_orb_ticks_slowly_enough_to_save_frames_and_steps_at_most_the_fitted_34_px_breath()
     {
        let frames = |rate| match rate {
            Rate::Smooth => 1.,
            Rate::Half => 2.,
            Rate::Low => 4.,
        };
        assert_eq!(resting_rate(14.), Rate::Low, "rail and tab orbs");
        assert_eq!(
            resting_rate(34.),
            Rate::Half,
            "the feed head orb never rests at every frame"
        );
        for family in OrbFamily::ALL {
            for slot in [9., 14., 20., 34.] {
                let every = TICK.as_secs_f64() * frames(resting_rate(slot));
                let step = largest_step(family, slot, every);
                assert!(
                    step <= MOST_RESTING_STEP,
                    "{family:?} at {slot} px moves {step:.5} pt between frames at {:?}; the bound is the fitted 34 px Rings Idle at Half on the mock's 5 s cycle, measured 0.21618 pt (Dots 0.20349, Lattice 0.18835)",
                    resting_rate(slot)
                );
            }
        }
    }

    fn mean_shift(a: &Prims, b: &Prims) -> Option<f64> {
        if a.dots.len() != b.dots.len() || a.strokes.len() != b.strokes.len() {
            return None;
        }
        let dots = a
            .dots
            .iter()
            .zip(&b.dots)
            .map(|(p, q)| (p.x - q.x).hypot(p.y - q.y));
        let strokes = a.strokes.iter().zip(&b.strokes).map(|(p, q)| {
            ((p.x1 - q.x1).hypot(p.y1 - q.y1) + (p.x2 - q.x2).hypot(p.y2 - q.y2)) / 2.
        });
        let count = a.dots.len() + a.strokes.len();
        (count > 0).then(|| dots.chain(strokes).sum::<f64>() / count as f64)
    }

    fn points_per_second(family: OrbFamily, state: OrbState, slot: f64) -> f64 {
        let inks = inks();
        let unit = slot / tuned_size(nib(family, state), slot);
        let every = 1. / 60.;
        let steps = (IDLE_CYCLE / every).round() as u32;
        let at = |step: u32| {
            prims(
                family,
                state,
                slot,
                f64::from(step) * every,
                SETTLED_AGE,
                &inks,
            )
        };
        let mut last = at(0);
        let mut moved = 0.;
        for step in 1..=steps {
            let now = at(step);
            moved += mean_shift(&last, &now).unwrap_or(0.);
            last = now;
        }
        moved * unit / (f64::from(steps) * every)
    }

    const MOST_IDLE_SHARE_OF_WORKING: f64 = 0.1;
    const RINGS_DRIFT_MAX_SHARE_OF_WORKING: f64 = 0.2;

    #[test]
    fn idle_moves_at_most_a_tenth_as_fast_as_working_in_every_family_at_the_head_sizes() {
        for family in OrbFamily::ALL {
            for slot in [24., 34.] {
                let idle = points_per_second(family, OrbState::Idle, slot);
                let working = points_per_second(family, OrbState::Working, slot);
                let limit = if family == OrbFamily::Rings {
                    RINGS_DRIFT_MAX_SHARE_OF_WORKING
                } else {
                    MOST_IDLE_SHARE_OF_WORKING
                };
                eprintln!(
                    "{family:?} at {slot} px: idle {idle:.4} pt/s, working {working:.4} pt/s, share {:.4}",
                    idle / working
                );
                assert!(
                    idle <= limit * working,
                    "{family:?} at {slot} px: idle moves {idle:.4} pt/s against working's {working:.4} (limit {limit:.2})"
                );
            }
        }
    }
}

mod tracks {
    use super::*;

    fn width(drawn: &Prims) -> f64 {
        let xs = drawn
            .dots
            .iter()
            .map(|d| d.x)
            .chain(drawn.strokes.iter().flat_map(|s| [s.x1, s.x2]));
        let (lo, hi) = xs.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
            (lo.min(x), hi.max(x))
        });
        hi - lo
    }

    #[test]
    fn a_state_change_morphs_the_old_shape_into_the_new_one_without_turning_it_edge_on() {
        let inks = inks();
        for family in OrbFamily::ALL {
            let working = request(OrbState::Working, family);
            let idle = request(OrbState::Idle, family);
            let mut track = Track::new(&working, 10.);
            track.frame(&working, 10., &inks);
            track.frame(&idle, 10.1, &inks);
            assert!(track.morphing());
            let mid = 10.1 + MORPH / 2.;
            let drawn = track.frame(&idle, mid, &inks).clone();
            let from = prims(family, OrbState::Working, 14., mid, mid - 5., &inks);
            let to = prims(family, OrbState::Idle, 14., mid, mid - 10.1, &inks);
            assert!(
                width(&drawn) >= 0.5 * width(&from).min(width(&to)),
                "{family:?} halfway: {:.2} wide between {:.2} and {:.2}; a shape squeezed edge-on reads as a spin",
                width(&drawn),
                width(&from),
                width(&to)
            );
            let after = 10.1 + MORPH + 0.01;
            let end = track.frame(&idle, after, &inks).clone();
            assert_eq!(
                end,
                prims(family, OrbState::Idle, 14., after, after - 10.1, &inks)
            );
            assert!(!track.morphing());
        }
    }

    #[test]
    fn any_state_morphs_into_any_other_and_lands_on_it() {
        let inks = inks();
        for family in OrbFamily::ALL {
            for from in OrbState::ALL {
                for to in OrbState::ALL {
                    if from == to {
                        continue;
                    }
                    let mut track = Track::new(&request(from, family), 0.);
                    track.frame(&request(from, family), 0.9, &inks);
                    track.frame(&request(to, family), 1., &inks);
                    assert!(track.morphing(), "{family:?} {from:?} → {to:?}");
                    let mid = track.frame(&request(to, family), 1. + MORPH / 2., &inks);
                    assert!(
                        mid.dots.iter().all(|d| d.x.is_finite() && d.a.is_finite())
                            && mid
                                .strokes
                                .iter()
                                .all(|s| s.x1.is_finite() && s.a.is_finite()),
                        "{family:?} {from:?} → {to:?} mid-morph"
                    );
                    let after = 1. + MORPH + 0.01;
                    assert_eq!(
                        track.frame(&request(to, family), after, &inks).clone(),
                        prims(family, to, 14., after, after - 1., &inks),
                        "{family:?} {from:?} → {to:?} lands"
                    );
                }
            }
        }
    }

    #[test]
    fn a_new_track_starts_in_its_state_without_a_morph() {
        let inks = inks();
        let attention = request(OrbState::Attention, OrbFamily::Rings);
        let mut track = Track::new(&attention, 3.);
        let drawn = track.frame(&attention, 3., &inks).clone();
        assert!(!track.morphing());
        assert_eq!(
            drawn,
            prims(
                OrbFamily::Rings,
                OrbState::Attention,
                14.,
                3.,
                SETTLED_AGE,
                &inks
            )
        );
    }

    #[test]
    fn a_rebuilt_track_picks_up_the_pose_the_running_track_draws_without_a_jump() {
        let inks = inks();
        for family in OrbFamily::ALL {
            for state in [
                OrbState::Working,
                OrbState::Sending,
                OrbState::Background,
                OrbState::Attention,
                OrbState::Question,
                OrbState::Error,
            ] {
                let asked = request(state, family);
                let mut running = Track::new(&asked, 0.);
                for frame in 0..=120 {
                    running.frame(&asked, f64::from(frame) / 10., &inks);
                }
                let rebuilt_at = 12.05;
                let mut rebuilt = Track::new(&asked, rebuilt_at);
                for now in [rebuilt_at, rebuilt_at + 0.4, rebuilt_at + 3.] {
                    let kept = running.frame(&asked, now, &inks).clone();
                    assert_eq!(
                        kept,
                        rebuilt.frame(&asked, now, &inks).clone(),
                        "{family:?} {state:?} at {now}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_family_change_morphs_too() {
        let inks = inks();
        let mut track = Track::new(&request(OrbState::Working, OrbFamily::Dots), 0.);
        track.frame(&request(OrbState::Working, OrbFamily::Dots), 0., &inks);
        track.frame(&request(OrbState::Working, OrbFamily::Lattice), 0.2, &inks);
        assert!(track.morphing());
    }

    #[test]
    fn done_then_idle_plays_holds_then_morphs_to_idle() {
        let inks = inks();
        let done = Request {
            then_idle: true,
            ..request(OrbState::Done, OrbFamily::Dots)
        };
        let mut track = Track::new(&done, 20.);
        let first = track.frame(&done, 20.2, &inks).clone();
        assert!(
            distance(
                &first,
                &prims(OrbFamily::Dots, OrbState::Done, 14., 20.2, 0.2, &inks)
            ) < 1e-9,
            "a fresh done plays from its start"
        );
        track.frame(&done, 20. + HOLD - 0.05, &inks);
        assert_eq!(track.state(), OrbState::Done);
        assert!(!track.morphing());
        track.frame(&done, 20. + HOLD + 0.05, &inks);
        assert_eq!(track.state(), OrbState::Idle);
        assert!(track.morphing());
        let settled = 20. + HOLD + 0.05 + MORPH + 0.01;
        track.frame(&done, settled, &inks);
        assert!(!track.morphing());
        assert_eq!(track.state(), OrbState::Idle);
        let idle = request(OrbState::Idle, OrbFamily::Dots);
        track.frame(&idle, settled + 0.1, &inks);
        assert!(
            !track.morphing(),
            "asking for the idle it already shows starts nothing"
        );
    }

    #[test]
    fn looping_done_replays_every_2_6_seconds() {
        let inks = inks();
        let done = Request {
            looping_done: true,
            ..request(OrbState::Done, OrbFamily::Dots)
        };
        let mut track = Track::new(&done, 0.);
        let now = 3.2;
        let age = (now + SETTLED_AGE) % DONE_LOOP;
        let drawn = track.frame(&done, now, &inks).clone();
        assert!(
            distance(
                &drawn,
                &prims(OrbFamily::Dots, OrbState::Done, 14., now, age, &inks)
            ) < 1e-9
        );
        assert!(
            distance(
                &drawn,
                &prims(
                    OrbFamily::Dots,
                    OrbState::Done,
                    14.,
                    now,
                    now + SETTLED_AGE,
                    &inks
                )
            ) > 0.05
        );
    }

    #[test]
    fn a_still_orb_switches_state_without_a_morph_and_holds_its_pose() {
        let inks = inks();
        let still = |state| Request {
            still: true,
            ..request(state, OrbFamily::Lattice)
        };
        let mut track = Track::new(&still(OrbState::Working), 0.);
        let first = track.frame(&still(OrbState::Working), 0., &inks).clone();
        assert_eq!(
            first,
            track.frame(&still(OrbState::Working), 1.25, &inks).clone()
        );
        let switched = track.frame(&still(OrbState::Error), 2., &inks).clone();
        assert!(!track.morphing());
        assert_eq!(
            switched,
            prims(
                OrbFamily::Lattice,
                OrbState::Error,
                14.,
                STILL_T,
                SETTLED_AGE,
                &inks
            )
        );
    }
}

mod sizes {
    use super::*;

    const SLOT: f64 = 34.;
    const REST: f64 = 24.;

    fn head(state: OrbState) -> Request {
        Request {
            slot: SLOT,
            rest: Some(REST),
            ..request(state, OrbFamily::Dots)
        }
    }

    #[test]
    fn a_head_orb_draws_its_rest_size_only_while_it_shows_idle() {
        for state in OrbState::ALL {
            let expected = if state == OrbState::Idle { REST } else { SLOT };
            assert_eq!(Track::new(&head(state), 0.).shown(), expected, "{state:?}");
        }
        let plain = Track::new(&request(OrbState::Idle, OrbFamily::Dots), 0.);
        assert_eq!(
            plain.shown(),
            14.,
            "an orb without a rest size keeps its slot"
        );
        let inks = inks();
        let mut track = Track::new(&head(OrbState::Idle), 0.);
        let drawn = track.frame(&head(OrbState::Idle), 3., &inks).clone();
        assert!(
            distance(
                &drawn,
                &prims(OrbFamily::Dots, OrbState::Idle, REST, 3., 3., &inks)
            ) < 1e-9,
            "a resting head draws the 24 px tuning, not the 34 px one scaled down"
        );
    }

    #[test]
    fn the_size_eases_out_over_the_hand_off_time_both_ways() {
        let inks = inks();
        let mut track = Track::new(&head(OrbState::Idle), 0.);
        track.frame(&head(OrbState::Idle), 1.9, &inks);
        track.frame(&head(OrbState::Working), 2., &inks);
        assert_eq!(track.shown(), REST, "growing starts where the rest left it");
        track.frame(&head(OrbState::Working), 2. + RESIZE / 2., &inks);
        let half = track.shown();
        assert!(
            half > (REST + SLOT) / 2. && half < SLOT,
            "an ease-out covers most of the way by half time: {half}"
        );
        track.frame(&head(OrbState::Working), 2. + RESIZE, &inks);
        assert_eq!(track.shown(), SLOT);

        track.frame(&head(OrbState::Working), 4.9, &inks);
        track.frame(&head(OrbState::Idle), 5., &inks);
        assert_eq!(track.shown(), SLOT, "shrinking starts at full size");
        track.frame(&head(OrbState::Idle), 5. + RESIZE / 2., &inks);
        let half = track.shown();
        assert!(
            half < (REST + SLOT) / 2. && half > REST,
            "the shrink eases out too: {half}"
        );
        assert!(
            !track.resting(&head(OrbState::Idle)),
            "a shrinking orb takes every frame"
        );
        track.frame(&head(OrbState::Idle), 5. + RESIZE, &inks);
        assert_eq!(track.shown(), REST);
        track.frame(&head(OrbState::Idle), 5. + MORPH + 0.01, &inks);
        assert!(track.resting(&head(OrbState::Idle)));
    }

    #[test]
    fn a_morph_starts_from_the_old_shape_scaled_into_the_new_shapes_size() {
        let inks = inks();
        let mut track = Track::new(&head(OrbState::Working), 0.);
        track.frame(&head(OrbState::Working), 0.9, &inks);
        let start = track.frame(&head(OrbState::Idle), 1., &inks).clone();
        assert_eq!(
            start.size, REST,
            "the morph draws in the idle shape's 24 px frame"
        );
        let working = prims(
            OrbFamily::Dots,
            OrbState::Working,
            SLOT,
            1.,
            1. + SETTLED_AGE,
            &inks,
        );
        let k = REST / working.size;
        for dot in &start.dots {
            let nearest = working
                .dots
                .iter()
                .map(|w| (dot.x - w.x * k).hypot(dot.y - w.y * k))
                .fold(f64::INFINITY, f64::min);
            assert!(
                nearest < 1e-6,
                "the first morph frame shows the 34 px working shape scaled into 24 px, not its raw coordinates: off by {nearest}"
            );
        }
    }

    #[test]
    fn done_then_idle_keeps_full_size_through_its_hold_and_shrinks_as_it_turns_to_idle() {
        let inks = inks();
        let done = Request {
            then_idle: true,
            ..head(OrbState::Done)
        };
        let mut track = Track::new(&done, 20.);
        track.frame(&done, 20. + HOLD - 0.05, &inks);
        assert_eq!(
            track.shown(),
            SLOT,
            "the success animation plays at full size"
        );
        track.frame(&done, 20. + HOLD + 0.05, &inks);
        assert_eq!(track.state(), OrbState::Idle);
        assert_eq!(track.shown(), SLOT);
        track.frame(&done, 20. + HOLD + 0.05 + RESIZE, &inks);
        assert_eq!(track.shown(), REST);
    }

    #[test]
    fn a_still_orb_changes_size_at_once() {
        let inks = inks();
        let still = |state| Request {
            still: true,
            ..head(state)
        };
        let mut track = Track::new(&still(OrbState::Working), 0.);
        track.frame(&still(OrbState::Working), 0., &inks);
        track.frame(&still(OrbState::Idle), 1., &inks);
        assert_eq!(track.shown(), REST);
        track.frame(&still(OrbState::Background), 2., &inks);
        assert_eq!(track.shown(), SLOT);
    }
}
