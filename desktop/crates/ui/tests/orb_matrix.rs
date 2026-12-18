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
    prims_for(OrbFamily::Matrix, motion, tier, slot, t, age, inks)
}

#[test]
fn a_feed_grid_keeps_every_dot_in_place_across_frames_so_a_morph_pairs_the_same_leds() {
    let inks = Inks::from_theme(&dark_theme());
    let layout = |prims: Prims| -> Vec<(f64, f64, f64)> {
        prims.dots.iter().map(|dot| (dot.x, dot.y, dot.r)).collect()
    };
    for motion in OrbMotion::ALL {
        let first = layout(drawn(motion, OrbTier::Large, 34., 0., 0., &inks));
        assert_eq!(first.len(), 49, "{motion:?} 7x7");
        for step in 1..60 {
            let t = f64::from(step) * 0.1;
            assert_eq!(
                layout(drawn(motion, OrbTier::Large, 34., t, t, &inks)),
                first,
                "{motion:?} at {t} s"
            );
        }
    }
}

#[test]
fn row_and_flat_tiers_light_a_five_by_five_grid_and_large_a_seven_by_seven() {
    let inks = Inks::from_theme(&dark_theme());
    for (slot, cells) in [(14., 25), (18., 25), (20., 25), (24., 49), (34., 49)] {
        assert_eq!(
            drawn(
                OrbMotion::State(OrbState::Working),
                OrbTier::Auto,
                slot,
                1.3,
                1.3,
                &inks,
            )
            .dots
            .len(),
            cells,
            "{slot} px"
        );
    }
    assert_eq!(
        drawn(
            OrbMotion::State(OrbState::Working),
            OrbTier::Flat,
            34.,
            1.3,
            1.3,
            &inks,
        )
        .dots
        .len(),
        25
    );
    assert_eq!(
        drawn(
            OrbMotion::State(OrbState::Working),
            OrbTier::Large,
            18.,
            1.3,
            1.3,
            &inks,
        )
        .dots
        .len(),
        49
    );
}

#[test]
fn all_twenty_nine_matrix_motions_draw_finite_visible_grids_across_all_three_tiers() {
    let inks = Inks::for_palette(
        &dark_theme(),
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    for (tier, slot, cells) in [
        (OrbTier::Large, 34., 49),
        (OrbTier::Small, 18., 25),
        (OrbTier::Flat, 16., 25),
    ] {
        for motion in OrbMotion::ALL {
            let frame = drawn(motion, tier, slot, 1.3, SETTLED_AGE, &inks);
            assert_eq!(frame.dots.len(), cells, "{motion:?} {tier:?}");
            assert!(frame.strokes.is_empty(), "{motion:?} {tier:?}");
            assert!(
                frame
                    .dots
                    .iter()
                    .all(|d| d.x.is_finite() && d.y.is_finite() && d.r > 0. && d.a.is_finite()),
                "{motion:?} {tier:?}"
            );
            assert!(
                frame.dots.iter().any(|d| d.a > 0.35),
                "{motion:?} {tier:?} draws visible lit LEDs"
            );
        }
    }
}

#[test]
fn question_draws_distinct_from_attention_at_both_5x5_and_7x7() {
    let inks = Inks::from_theme(&dark_theme());
    for (tier, slot) in [
        (OrbTier::Small, 14.),
        (OrbTier::Flat, 16.),
        (OrbTier::Large, 34.),
    ] {
        let alphas = |state| {
            drawn(OrbMotion::State(state), tier, slot, 0.9, 0.9, &inks)
                .dots
                .iter()
                .map(|dot| dot.a)
                .collect::<Vec<_>>()
        };
        assert_ne!(
            alphas(OrbState::Question),
            alphas(OrbState::Attention),
            "{tier:?} at {slot} px"
        );
    }
}

#[test]
fn working_thinking_and_writing_draw_distinct_approved_matrix_motions() {
    let inks = Inks::from_theme(&dark_theme());
    for (tier, slot) in [(OrbTier::Flat, 16.), (OrbTier::Large, 34.)] {
        let alphas = |state| {
            drawn(OrbMotion::State(state), tier, slot, 1.3, 1.3, &inks)
                .dots
                .iter()
                .map(|dot| (dot.a * 1000.).round() as i64)
                .collect::<Vec<_>>()
        };
        let w = alphas(OrbState::Working);
        let th = alphas(OrbState::Thinking);
        let wr = alphas(OrbState::Writing);
        assert_ne!(w, th, "Working (Dynamo) != Thinking (Classic) at {tier:?}");
        assert_ne!(w, wr, "Working (Dynamo) != Writing (Original) at {tier:?}");
        assert_ne!(
            th, wr,
            "Thinking (Classic) != Writing (Original) at {tier:?}"
        );
    }
}

#[test]
fn todo_pending_seed_and_todo_working_stitch_render_valid_5x5_and_7x7_grids() {
    let inks = Inks::for_palette(
        &dark_theme(),
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    for (tier, slot, cells) in [(OrbTier::Flat, 16., 25), (OrbTier::Large, 34., 49)] {
        let pending = drawn(OrbMotion::TodoPending, tier, slot, 0.5, 0.5, &inks);
        let working_a = drawn(OrbMotion::TodoWorking, tier, slot, 0.5, 0.5, &inks);
        let working_b = drawn(OrbMotion::TodoWorking, tier, slot, 1.3, 1.3, &inks);
        assert_eq!(pending.dots.len(), cells);
        assert_eq!(working_a.dots.len(), cells);
        assert!(pending.dots.iter().any(|dot| dot.a > 0.3));
        assert_ne!(working_a, working_b, "Stitch animates over time");
        assert_ne!(pending, working_a, "Seed differs from Stitch");
    }
}

#[test]
fn palettes_and_hot_highlights_render_expected_matrix_colors() {
    let theme = dark_theme();
    let custom = OrbColors::new(
        Rgba {
            r: 0.95,
            g: 0.35,
            b: 0.1,
            a: 1.,
        },
        Rgba {
            r: 0.1,
            g: 0.85,
            b: 0.65,
            a: 1.,
        },
        Rgba {
            r: 0.72,
            g: 0.25,
            b: 0.95,
            a: 1.,
        },
    );
    let tinted = Inks::for_palette(
        &theme,
        OrbPalette::new(OrbPaletteMode::Tinted, OrbStatusColors::Special, custom),
    );
    let attention = drawn(
        OrbMotion::State(OrbState::Attention),
        OrbTier::Large,
        34.,
        0.4,
        0.4,
        &tinted,
    );
    let special_needs = tinted
        .state_palette(OrbMotion::State(OrbState::Attention), OrbFamily::Matrix)
        .main;
    assert!(attention.dots.iter().any(|dot| dot.ink.b > special_needs.b));
    assert!(attention.dots.iter().any(|dot| (dot.a - 0.12).abs() < 1e-9));

    let palette_status = Inks::for_palette(
        &theme,
        OrbPalette::new(OrbPaletteMode::Tinted, OrbStatusColors::Palette, custom),
    );
    let attention_inherited = drawn(
        OrbMotion::State(OrbState::Attention),
        OrbTier::Large,
        34.,
        0.4,
        0.4,
        &palette_status,
    );
    assert_ne!(attention.dots[0].ink, attention_inherited.dots[0].ink);

    let full_palette = Inks::for_palette(
        &theme,
        OrbPalette::new(OrbPaletteMode::Full, OrbStatusColors::Palette, custom),
    );
    let done_inherited = drawn(
        OrbMotion::State(OrbState::Done),
        OrbTier::Flat,
        16.,
        1.0,
        SETTLED_AGE,
        &full_palette,
    );
    let error_inherited = drawn(
        OrbMotion::State(OrbState::Error),
        OrbTier::Flat,
        16.,
        1.0,
        SETTLED_AGE,
        &full_palette,
    );
    assert_ne!(done_inherited.dots[0].ink, error_inherited.dots[0].ink);
}

#[test]
fn matrix_seal_and_fracture_share_the_check_and_x_path_with_a_large_only_border() {
    let inks = Inks::from_theme(&dark_theme());
    let done_5 = drawn(
        OrbMotion::State(OrbState::Done),
        OrbTier::Flat,
        16.,
        1.,
        SETTLED_AGE,
        &inks,
    );
    let updated_5 = drawn(
        OrbMotion::State(OrbState::Updated),
        OrbTier::Flat,
        16.,
        1.,
        SETTLED_AGE,
        &inks,
    );
    assert_eq!(done_5, updated_5);

    let err_5 = drawn(
        OrbMotion::State(OrbState::Error),
        OrbTier::Flat,
        16.,
        1.,
        SETTLED_AGE,
        &inks,
    );
    let fail_5 = drawn(
        OrbMotion::State(OrbState::UpdateFailed),
        OrbTier::Flat,
        16.,
        1.,
        SETTLED_AGE,
        &inks,
    );
    assert_eq!(err_5, fail_5);

    let done_7 = drawn(
        OrbMotion::State(OrbState::Done),
        OrbTier::Large,
        34.,
        1.,
        SETTLED_AGE,
        &inks,
    );
    let updated_7 = drawn(
        OrbMotion::State(OrbState::Updated),
        OrbTier::Large,
        34.,
        1.,
        SETTLED_AGE,
        &inks,
    );
    assert_ne!(done_7, updated_7);
    assert!(updated_7.dots[1].a > done_7.dots[1].a);

    let err_7 = drawn(
        OrbMotion::State(OrbState::Error),
        OrbTier::Large,
        34.,
        1.,
        SETTLED_AGE,
        &inks,
    );
    let fail_7 = drawn(
        OrbMotion::State(OrbState::UpdateFailed),
        OrbTier::Large,
        34.,
        1.,
        SETTLED_AGE,
        &inks,
    );
    assert_ne!(err_7, fail_7);
    assert!(fail_7.dots[1].a > err_7.dots[1].a);
}

#[test]
fn shared_endings_keep_caller_specific_lifetimes_across_special_and_palette_modes() {
    let theme = dark_theme();
    for status in OrbStatusColors::ALL {
        let inks = Inks::for_palette(
            &theme,
            OrbPalette::new(OrbPaletteMode::Full, status, OrbColors::DEFAULT),
        );

        let todo_done = Request {
            state: OrbState::Done,
            task: Some(TaskMark::Completed),
            family: OrbFamily::Matrix,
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
        let later = todo_track.frame(&todo_done, 20., &inks).clone();
        assert_eq!(early, later, "completed todo stays checked ({status:?})");
        assert!(later.dots.iter().any(|d| d.a > 0.8));

        let updated_vanish = Request {
            state: OrbState::Updated,
            task: None,
            family: OrbFamily::Matrix,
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
        assert!(
            gone.dots.iter().all(|d| f64::from(d.ink.a) * d.a < 1e-4),
            "Updated with vanish fades away ({status:?})"
        );
    }
}

#[test]
fn every_family_renders_all_twenty_nine_flat_motions_and_holds_still_when_reduced() {
    let inks = Inks::for_palette(
        &dark_theme(),
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    for family in OrbFamily::ALL {
        for motion in OrbMotion::ALL {
            let drawn = prims_for(family, motion, OrbTier::Flat, 16., 1.3, SETTLED_AGE, &inks);
            assert!(
                !drawn.dots.is_empty() || !drawn.strokes.is_empty(),
                "{family:?} {motion:?} flat draws primitives"
            );
            assert!(
                drawn.dots.iter().all(|d| {
                    d.x.is_finite()
                        && d.y.is_finite()
                        && d.r.is_finite()
                        && d.a.is_finite()
                        && (-4.0..=20.0).contains(&d.x)
                        && (-4.0..=20.0).contains(&d.y)
                }) && drawn.strokes.iter().all(|s| {
                    s.x1.is_finite()
                        && s.y1.is_finite()
                        && s.x2.is_finite()
                        && s.y2.is_finite()
                        && s.w.is_finite()
                        && s.a.is_finite()
                }),
                "{family:?} {motion:?} flat primitives stay finite and bounded"
            );
        }

        let still_req = Request {
            state: OrbState::Working,
            task: None,
            family,
            tier: OrbTier::Flat,
            slot: 16.,
            rest: None,
            then_idle: false,
            looping_done: false,
            vanish: false,
            still: true,
        };
        let mut track = Track::new(&still_req, 0.);
        let a = track.frame(&still_req, 0.1, &inks).clone();
        let b = track.frame(&still_req, 3.7, &inks).clone();
        assert_eq!(a, b, "{family:?} flat holds still under reduced motion");
    }
}
