use gpui::Rgba;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{
    Inks, OrbColors, OrbFamily, OrbMotion, OrbPalette, OrbPaletteMode, OrbState, OrbStatusColors,
    OrbTier, Prims, Request, SETTLED_AGE, TaskMark, Track, prims_for,
};

fn dark_theme() -> minicode_theme::Theme {
    derive_theme(&DEFAULT_APPEARANCE)
}

fn drawn(motion: OrbMotion, tier: OrbTier, slot: f64, t: f64, age: f64, inks: &Inks) -> Prims {
    prims_for(OrbFamily::Dots, motion, tier, slot, t, age, inks)
}

#[test]
fn all_twenty_nine_dots_motions_render_finite_visible_primitives_across_tiers() {
    let inks = Inks::for_palette(
        &dark_theme(),
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    for (tier, slot) in [
        (OrbTier::Large, 34.),
        (OrbTier::Small, 18.),
        (OrbTier::Flat, 16.),
    ] {
        for motion in OrbMotion::ALL {
            let frame = drawn(motion, tier, slot, 1.3, SETTLED_AGE, &inks);
            assert!(
                !frame.dots.is_empty(),
                "Dots {motion:?} {tier:?} draws dots"
            );
            assert!(
                frame
                    .dots
                    .iter()
                    .all(|d| d.x.is_finite() && d.y.is_finite() && d.r > 0. && d.a.is_finite()),
                "Dots {motion:?} {tier:?} dots stay finite"
            );
            assert!(
                frame.dots.iter().any(|d| d.a > 0.25),
                "Dots {motion:?} {tier:?} draws visible dots"
            );
        }
    }
}

#[test]
fn dots_working_classic_thinking_ripple_and_writing_typeset_are_distinct_across_tiers() {
    let inks = Inks::for_palette(
        &dark_theme(),
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    for (tier, slot) in [
        (OrbTier::Large, 34.),
        (OrbTier::Small, 18.),
        (OrbTier::Flat, 16.),
    ] {
        let w = drawn(
            OrbMotion::State(OrbState::Working),
            tier,
            slot,
            1.3,
            1.3,
            &inks,
        );
        let th = drawn(
            OrbMotion::State(OrbState::Thinking),
            tier,
            slot,
            1.3,
            1.3,
            &inks,
        );
        let wr = drawn(
            OrbMotion::State(OrbState::Writing),
            tier,
            slot,
            1.3,
            1.3,
            &inks,
        );
        assert_ne!(w, th, "Working != Thinking at {tier:?}");
        assert_ne!(w, wr, "Working != Writing at {tier:?}");
        assert_ne!(th, wr, "Thinking != Writing at {tier:?}");
    }
}

#[test]
fn dots_dedicated_flat_variants_match_scan_accelerator_and_rewind_dot_counts() {
    let inks = Inks::for_palette(
        &dark_theme(),
        OrbPalette::new(
            OrbPaletteMode::Tinted,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    let scan = drawn(
        OrbMotion::State(OrbState::Reading),
        OrbTier::Flat,
        16.,
        1.1,
        1.1,
        &inks,
    );
    assert_eq!(scan.dots.len(), 3 + 5 + 5 + 3);

    let accel = drawn(
        OrbMotion::State(OrbState::Running),
        OrbTier::Flat,
        16.,
        1.1,
        1.1,
        &inks,
    );
    assert_eq!(accel.dots.len(), 3 * 4);

    let rewind = drawn(
        OrbMotion::State(OrbState::Retry),
        OrbTier::Flat,
        16.,
        1.1,
        1.1,
        &inks,
    );
    assert_eq!(rewind.dots.len(), 3 * 4 + 2);
}

#[test]
fn dots_satellite_eclipse_and_braid_animate_smoothly_and_differ_across_tiers() {
    let inks = Inks::for_palette(
        &dark_theme(),
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    for (tier, slot) in [
        (OrbTier::Large, 34.),
        (OrbTier::Small, 18.),
        (OrbTier::Flat, 16.),
    ] {
        for state in [
            OrbState::BackgroundCommand,
            OrbState::Background,
            OrbState::Agents,
        ] {
            let a = drawn(OrbMotion::State(state), tier, slot, 0.5, 0.5, &inks);
            let b = drawn(OrbMotion::State(state), tier, slot, 1.4, 1.4, &inks);
            assert_ne!(a, b, "Dots {state:?} animates at {tier:?}");
        }
        let sat = drawn(
            OrbMotion::State(OrbState::BackgroundCommand),
            tier,
            slot,
            1.1,
            1.1,
            &inks,
        );
        let ecl = drawn(
            OrbMotion::State(OrbState::Background),
            tier,
            slot,
            1.1,
            1.1,
            &inks,
        );
        assert_ne!(sat, ecl, "Satellite != Eclipse at {tier:?}");
    }
}

#[test]
fn dots_unified_bloom_and_rift_burst_then_settle_to_classic_2d_marks_with_caller_lifetimes() {
    let theme = dark_theme();
    let custom = OrbColors::new(
        Rgba {
            r: 0.9,
            g: 0.4,
            b: 0.15,
            a: 1.,
        },
        Rgba {
            r: 0.15,
            g: 0.85,
            b: 0.65,
            a: 1.,
        },
        Rgba {
            r: 0.75,
            g: 0.3,
            b: 0.95,
            a: 1.,
        },
    );

    for status in OrbStatusColors::ALL {
        let inks = Inks::for_palette(
            &theme,
            OrbPalette::new(OrbPaletteMode::Full, status, custom),
        );

        let done_burst = drawn(
            OrbMotion::State(OrbState::Done),
            OrbTier::Flat,
            16.,
            0.,
            0.45,
            &inks,
        );
        let upd_burst = drawn(
            OrbMotion::State(OrbState::Updated),
            OrbTier::Flat,
            16.,
            0.,
            0.45,
            &inks,
        );
        assert_eq!(done_burst, upd_burst, "Done and Updated share Bloom");
        assert_eq!(
            done_burst.dots.len(),
            10 + 7,
            "10 burst dots + 7 check dots"
        );

        let done_settled = drawn(
            OrbMotion::State(OrbState::Done),
            OrbTier::Flat,
            16.,
            0.,
            1.5,
            &inks,
        );
        assert_eq!(
            done_settled.dots.len(),
            7,
            "burst fades leaving normal 2D check"
        );

        let err_burst = drawn(
            OrbMotion::State(OrbState::Error),
            OrbTier::Flat,
            16.,
            0.,
            0.35,
            &inks,
        );
        let fail_burst = drawn(
            OrbMotion::State(OrbState::UpdateFailed),
            OrbTier::Flat,
            16.,
            0.,
            0.35,
            &inks,
        );
        assert_eq!(err_burst, fail_burst, "Error and UpdateFailed share Rift");
        assert_eq!(err_burst.dots.len(), 8 + 13, "8 burst dots + 13 X dots");

        let err_settled = drawn(
            OrbMotion::State(OrbState::Error),
            OrbTier::Flat,
            16.,
            0.,
            1.5,
            &inks,
        );
        assert_eq!(
            err_settled.dots.len(),
            13,
            "burst fades leaving normal 2D X"
        );

        let todo_done = Request {
            state: OrbState::Done,
            task: Some(TaskMark::Completed),
            family: OrbFamily::Dots,
            tier: OrbTier::Flat,
            slot: 16.,
            rest: None,
            then_idle: false,
            looping_done: false,
            vanish: false,
            still: false,
        };
        let mut todo_track = Track::new(&todo_done, 0.);
        let early = todo_track.frame(&todo_done, 1., &inks).clone();
        let later = todo_track.frame(&todo_done, 25., &inks).clone();
        assert_eq!(early, later);
        assert_eq!(later.dots.len(), 7);
        assert!(later.dots.iter().all(|d| f64::from(d.ink.a) * d.a > 0.9));

        let updated_vanish = Request {
            state: OrbState::Updated,
            task: None,
            family: OrbFamily::Dots,
            tier: OrbTier::Flat,
            slot: 16.,
            rest: None,
            then_idle: false,
            looping_done: false,
            vanish: true,
            still: false,
        };
        let mut upd_track = Track::new(&updated_vanish, 0.);
        let fresh = upd_track.frame(&updated_vanish, 0.5, &inks).clone();
        let gone = upd_track.frame(&updated_vanish, 10., &inks).clone();
        assert!(fresh.dots.iter().any(|d| d.a > 0.8));
        assert!(gone.dots.iter().all(|d| f64::from(d.ink.a) * d.a < 1e-4));
    }
}

#[test]
fn classic_3d_dots_working_and_other_families_use_depth_palette_and_bright_tips() {
    let theme = dark_theme();
    let full = Inks::for_palette(
        &theme,
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    let working = drawn(
        OrbMotion::State(OrbState::Working),
        OrbTier::Large,
        34.,
        1.1,
        1.1,
        &full,
    );
    let min_b = working
        .dots
        .iter()
        .map(|d| d.ink.b)
        .fold(f32::INFINITY, f32::min);
    let max_b = working
        .dots
        .iter()
        .map(|d| d.ink.b)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_r = working
        .dots
        .iter()
        .map(|d| d.ink.r)
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max_b - min_b > 0.15,
        "3D Dots Working carries depth-graded palette variation"
    );
    assert!(
        max_r > OrbColors::DEFAULT.main.r + 0.15,
        "3D Dots Working emits bright glint tips toward shine"
    );

    let full_palette = Inks::for_palette(
        &theme,
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Palette,
            OrbColors::DEFAULT,
        ),
    );
    for family in [OrbFamily::Dots, OrbFamily::Rings, OrbFamily::Lattice] {
        let special = prims_for(
            family,
            OrbMotion::State(OrbState::Attention),
            OrbTier::Large,
            34.,
            1.1,
            1.1,
            &full,
        );
        let inherited = prims_for(
            family,
            OrbMotion::State(OrbState::Attention),
            OrbTier::Large,
            34.,
            1.1,
            1.1,
            &full_palette,
        );
        assert_ne!(
            special, inherited,
            "3D {family:?} Attention respects Special vs Palette status colors"
        );
    }
}
