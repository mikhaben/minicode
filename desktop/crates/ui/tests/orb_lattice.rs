use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{
    Inks, OrbColors, OrbFamily, OrbMotion, OrbPalette, OrbPaletteMode, OrbState, OrbStatusColors,
    OrbTier, Prims, Request, SETTLED_AGE, TaskMark, Track, prims_for,
};

fn inks_with(mode: OrbPaletteMode, status: OrbStatusColors) -> Inks {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    Inks::for_palette(&theme, OrbPalette::new(mode, status, OrbColors::DEFAULT))
}

fn drawn(motion: OrbMotion, tier: OrbTier, slot: f64, t: f64, age: f64, inks: &Inks) -> Prims {
    prims_for(OrbFamily::Lattice, motion, tier, slot, t, age, inks)
}

#[test]
fn lattice_renders_all_29_approved_motions_across_tiers_with_valid_geometry() {
    let inks = inks_with(OrbPaletteMode::Full, OrbStatusColors::Special);
    for motion in OrbMotion::ALL {
        for (tier, slot) in [
            (OrbTier::Large, 34.),
            (OrbTier::Small, 18.),
            (OrbTier::Flat, 16.),
        ] {
            let frame = drawn(motion, tier, slot, 1.1, SETTLED_AGE, &inks);
            assert!(
                !frame.dots.is_empty() || !frame.strokes.is_empty() || !frame.tris.is_empty(),
                "{motion:?} {tier:?} drew nothing"
            );
            assert!(
                frame.dots.iter().all(|d| {
                    d.x.is_finite()
                        && d.y.is_finite()
                        && d.r.is_finite()
                        && d.r > 0.
                        && d.a.is_finite()
                }) && frame.strokes.iter().all(|s| {
                    s.x1.is_finite()
                        && s.y1.is_finite()
                        && s.x2.is_finite()
                        && s.y2.is_finite()
                        && s.w.is_finite()
                        && s.w > 0.
                        && s.a.is_finite()
                }) && frame.tris.iter().all(|tr| {
                    tr.p.iter().all(|pt| pt[0].is_finite() && pt[1].is_finite()) && tr.a.is_finite()
                }),
                "{motion:?} {tier:?} had non-finite geometry"
            );
        }
    }
}

#[test]
fn lattice_critical_3d_2d_splits_and_facets_match_approved_picks() {
    let inks = inks_with(OrbPaletteMode::Full, OrbStatusColors::Special);

    let working_3d = drawn(
        OrbMotion::State(OrbState::Working),
        OrbTier::Large,
        34.,
        1.1,
        SETTLED_AGE,
        &inks,
    );
    let working_2d = drawn(
        OrbMotion::State(OrbState::Working),
        OrbTier::Flat,
        16.,
        1.1,
        SETTLED_AGE,
        &inks,
    );
    assert_eq!((working_3d.dots.len(), working_3d.strokes.len()), (12, 30));
    assert_eq!(working_2d.dots.len(), 9);
    assert_eq!(working_2d.strokes.len(), 8);

    let thinking_3d = drawn(
        OrbMotion::State(OrbState::Thinking),
        OrbTier::Large,
        34.,
        1.1,
        SETTLED_AGE,
        &inks,
    );
    let thinking_2d = drawn(
        OrbMotion::State(OrbState::Thinking),
        OrbTier::Flat,
        16.,
        1.1,
        SETTLED_AGE,
        &inks,
    );
    assert!(thinking_3d.dots.len() > 12);
    assert!(thinking_3d.strokes.len() > 30);
    assert_eq!(thinking_2d.tris.len(), 6);
    assert_eq!(thinking_2d.dots.len(), 7);

    let sending_3d = drawn(
        OrbMotion::State(OrbState::Sending),
        OrbTier::Large,
        34.,
        0.35,
        SETTLED_AGE,
        &inks,
    );
    let sending_2d = drawn(
        OrbMotion::State(OrbState::Sending),
        OrbTier::Flat,
        16.,
        0.35,
        SETTLED_AGE,
        &inks,
    );
    assert_eq!((sending_3d.dots.len(), sending_3d.strokes.len()), (8, 12));
    assert_eq!(sending_2d.strokes.len(), 4);
    assert!(sending_2d.dots.len() >= 10);

    let limit_3d = drawn(
        OrbMotion::State(OrbState::Limit),
        OrbTier::Large,
        34.,
        1.1,
        SETTLED_AGE,
        &inks,
    );
    let limit_2d = drawn(
        OrbMotion::State(OrbState::Limit),
        OrbTier::Flat,
        16.,
        1.1,
        SETTLED_AGE,
        &inks,
    );
    assert_eq!(limit_3d.strokes.len(), 16);
    assert_eq!(limit_2d.strokes.len(), 6);

    let retry_3d = drawn(
        OrbMotion::State(OrbState::Retry),
        OrbTier::Large,
        34.,
        1.1,
        SETTLED_AGE,
        &inks,
    );
    let retry_2d = drawn(
        OrbMotion::State(OrbState::Retry),
        OrbTier::Flat,
        16.,
        1.1,
        SETTLED_AGE,
        &inks,
    );
    assert_eq!((retry_3d.dots.len(), retry_3d.strokes.len()), (4, 6));
    assert!(retry_2d.strokes.len() >= 7);

    for state in [
        OrbState::Exploring,
        OrbState::Web,
        OrbState::Background,
        OrbState::Attention,
    ] {
        let large = drawn(
            OrbMotion::State(state),
            OrbTier::Large,
            34.,
            1.1,
            SETTLED_AGE,
            &inks,
        );
        assert!(
            !large.tris.is_empty(),
            "3D Lattice {state:?} should draw crystal facets"
        );
    }

    let tool_3d = drawn(
        OrbMotion::State(OrbState::Tool),
        OrbTier::Large,
        34.,
        1.1,
        SETTLED_AGE,
        &inks,
    );
    let tool_3d_later = drawn(
        OrbMotion::State(OrbState::Tool),
        OrbTier::Large,
        34.,
        2.4,
        SETTLED_AGE,
        &inks,
    );
    assert_ne!(tool_3d, tool_3d_later);
}

#[test]
fn lattice_uses_classic_done_and_error_for_sessions_and_cut_crack_for_updates() {
    let inks = inks_with(OrbPaletteMode::Full, OrbStatusColors::Special);

    let done_2d = drawn(
        OrbMotion::State(OrbState::Done),
        OrbTier::Flat,
        16.,
        1.1,
        0.3,
        &inks,
    );
    let updated_2d = drawn(
        OrbMotion::State(OrbState::Updated),
        OrbTier::Flat,
        16.,
        1.1,
        0.3,
        &inks,
    );
    assert_ne!(
        done_2d, updated_2d,
        "2D Updated uses Cut with flashing diamond"
    );
    assert!(updated_2d.strokes.len() > done_2d.strokes.len());

    let error_2d = drawn(
        OrbMotion::State(OrbState::Error),
        OrbTier::Flat,
        16.,
        1.1,
        0.3,
        &inks,
    );
    let failed_2d = drawn(
        OrbMotion::State(OrbState::UpdateFailed),
        OrbTier::Flat,
        16.,
        1.1,
        0.3,
        &inks,
    );
    assert_ne!(
        error_2d, failed_2d,
        "2D UpdateFailed uses Crack with flashing diamond"
    );
    assert!(failed_2d.strokes.len() > error_2d.strokes.len());

    let req = Request {
        state: OrbState::Done,
        task: Some(TaskMark::Completed),
        family: OrbFamily::Lattice,
        tier: OrbTier::Flat,
        slot: 14.,
        rest: None,
        then_idle: false,
        looping_done: false,
        vanish: false,
        still: false,
    };
    let mut track = Track::new(&req, 0.);
    let later = track.frame(&req, 12., &inks);
    assert!(!later.strokes.is_empty());
    assert!(later.strokes.iter().all(|s| s.a > 0.5));
}

#[test]
fn lattice_palette_special_vs_inherit_controls_semantic_states() {
    let special = inks_with(OrbPaletteMode::Full, OrbStatusColors::Special);
    let inherit = inks_with(OrbPaletteMode::Full, OrbStatusColors::Palette);
    for state in [
        OrbState::Attention,
        OrbState::Question,
        OrbState::Limit,
        OrbState::Retry,
        OrbState::Done,
        OrbState::Error,
        OrbState::Updated,
        OrbState::UpdateFailed,
    ] {
        let a = drawn(
            OrbMotion::State(state),
            OrbTier::Flat,
            16.,
            1.1,
            SETTLED_AGE,
            &special,
        );
        let b = drawn(
            OrbMotion::State(state),
            OrbTier::Flat,
            16.,
            1.1,
            SETTLED_AGE,
            &inherit,
        );
        assert_ne!(a, b, "Lattice {state:?} should respect Special vs Palette");
    }
}
