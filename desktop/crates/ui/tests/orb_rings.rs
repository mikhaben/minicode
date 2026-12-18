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
    prims_for(OrbFamily::Rings, motion, tier, slot, t, age, inks)
}

#[test]
fn all_twenty_nine_rings_motions_render_finite_visible_strokes_across_tiers() {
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
                !frame.strokes.is_empty(),
                "Rings {motion:?} {tier:?} draws strokes"
            );
            assert!(
                frame.strokes.iter().all(|s| {
                    s.x1.is_finite()
                        && s.y1.is_finite()
                        && s.x2.is_finite()
                        && s.y2.is_finite()
                        && s.w > 0.
                        && s.a.is_finite()
                }),
                "Rings {motion:?} {tier:?} strokes stay finite"
            );
            assert!(
                frame.strokes.iter().any(|s| s.a > 0.25),
                "Rings {motion:?} {tier:?} draws visible strokes"
            );
        }
    }
}

#[test]
fn rings_has_no_white_decorative_dots_across_all_twenty_nine_motions() {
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
            let frame = drawn(motion, tier, slot, 1.1, SETTLED_AGE, &inks);
            for dot in &frame.dots {
                let near_white = dot.ink.r > 0.92 && dot.ink.g > 0.92 && dot.ink.b > 0.92;
                assert!(
                    !near_white,
                    "Rings {motion:?} {tier:?} drew a white dot {:?}",
                    dot.ink
                );
            }
            if tier == OrbTier::Flat && motion != OrbMotion::State(OrbState::Question) {
                assert!(
                    frame.dots.is_empty(),
                    "Rings {motion:?} Flat draws pure strokes"
                );
            }
        }
    }
}

#[test]
fn rings_working_classic_thinking_synapse_and_writing_signature_are_distinct() {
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
fn rings_gears_iris_eclipse_gate_curiosity_hourglass_and_tasks_animate_and_respect_palettes() {
    let theme = dark_theme();
    let custom = OrbColors::new(
        Rgba {
            r: 0.95,
            g: 0.4,
            b: 0.12,
            a: 1.,
        },
        Rgba {
            r: 0.12,
            g: 0.88,
            b: 0.62,
            a: 1.,
        },
        Rgba {
            r: 0.78,
            g: 0.28,
            b: 0.96,
            a: 1.,
        },
    );
    let special = Inks::for_palette(
        &theme,
        OrbPalette::new(OrbPaletteMode::Full, OrbStatusColors::Special, custom),
    );
    let palette = Inks::for_palette(
        &theme,
        OrbPalette::new(OrbPaletteMode::Full, OrbStatusColors::Palette, custom),
    );

    for (tier, slot) in [
        (OrbTier::Large, 34.),
        (OrbTier::Small, 18.),
        (OrbTier::Flat, 16.),
    ] {
        for motion in [
            OrbMotion::State(OrbState::BackgroundCommand),
            OrbMotion::State(OrbState::Tool),
            OrbMotion::State(OrbState::Background),
            OrbMotion::State(OrbState::Attention),
            OrbMotion::State(OrbState::Question),
            OrbMotion::State(OrbState::Limit),
            OrbMotion::State(OrbState::Updating),
            OrbMotion::TodoWorking,
        ] {
            let a = drawn(motion, tier, slot, 0.4, 0.4, &special);
            let b = drawn(motion, tier, slot, 1.6, 1.6, &special);
            assert_ne!(a, b, "Rings {motion:?} animates at {tier:?}");
        }
        assert_ne!(
            drawn(
                OrbMotion::State(OrbState::Attention),
                tier,
                slot,
                1.1,
                1.1,
                &special
            ),
            drawn(
                OrbMotion::State(OrbState::Attention),
                tier,
                slot,
                1.1,
                1.1,
                &palette
            ),
            "Rings Gate respects Special vs Palette at {tier:?}"
        );
    }

    let todo_done = Request {
        state: OrbState::Done,
        task: Some(TaskMark::Completed),
        family: OrbFamily::Rings,
        tier: OrbTier::Flat,
        slot: 16.,
        rest: None,
        then_idle: false,
        looping_done: false,
        vanish: false,
        still: false,
    };
    let mut track = Track::new(&todo_done, 0.);
    let early = track.frame(&todo_done, 1., &special).clone();
    let later = track.frame(&todo_done, 20., &special).clone();
    assert_eq!(early, later);
    assert!(!later.strokes.is_empty());
}
