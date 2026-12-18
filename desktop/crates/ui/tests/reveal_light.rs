use std::time::Duration;

use minicode_ui::reveal_light::{REVEAL_LIGHT, reveal_pose};

fn at(ms: u64, moving: bool) -> minicode_ui::reveal_light::RevealPose {
    reveal_pose(Duration::from_millis(ms), moving)
}

#[test]
fn the_band_crosses_the_row_once_and_leaves_before_the_light_fades() {
    let lefts: Vec<f32> = (0..=1100)
        .step_by(50)
        .filter_map(|ms| at(ms, true).band.map(|band| band.left))
        .collect();
    assert!(
        lefts.first().is_some_and(|left| *left < 0.),
        "it enters from the left"
    );
    assert!(
        lefts.windows(2).all(|pair| pair[0] <= pair[1]),
        "one pass, left to right"
    );
    assert!(
        at(1100, true).band.is_none(),
        "and it is gone after the sweep"
    );
    assert!(
        at(1000, true)
            .band
            .is_some_and(|band| band.left > 0.9 - 0.45)
    );
}

#[test]
fn the_row_glow_rises_holds_then_fades_out_by_the_end() {
    assert!(at(0, true).glow < 0.05);
    assert_eq!(
        at(600, true).glow,
        1.,
        "held at full while the band crosses"
    );
    let fading = at(1900, true).glow;
    assert!(fading > 0. && fading < 1., "fading at {fading}");
    assert_eq!(
        reveal_pose(REVEAL_LIGHT, true).glow,
        0.,
        "dark when the timer clears it"
    );
}

#[test]
fn reduced_motion_shows_a_still_light_with_no_band_until_it_clears() {
    for ms in [0, 600, 2000] {
        let pose = at(ms, false);
        assert_eq!(pose.glow, 1., "still at {ms} ms");
        assert!(pose.band.is_none());
    }
    assert_eq!(reveal_pose(REVEAL_LIGHT, false).glow, 0.);
}
