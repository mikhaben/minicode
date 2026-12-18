use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{
    Inks, MORPH, OrbFamily, OrbState, OrbTier, Prims, Request, Track, UPDATE_FAILED_GONE,
    UPDATED_GONE, VANISHING,
};

const FRAME: f64 = 1. / 60.;

fn most_seen(drawn: &Prims) -> f64 {
    let dots = drawn.dots.iter().map(|d| d.a * f64::from(d.ink.a));
    let strokes = drawn.strokes.iter().map(|s| s.a * f64::from(s.ink.a));
    dots.chain(strokes).fold(0., f64::max)
}

#[test]
fn an_update_ending_is_gone_when_its_app_removes_it_unless_it_is_kept() {
    let inks = Inks::from_theme(&derive_theme(&DEFAULT_APPEARANCE));
    for family in OrbFamily::ALL {
        for (state, gone) in [
            (OrbState::Updated, UPDATED_GONE),
            (OrbState::UpdateFailed, UPDATE_FAILED_GONE),
        ] {
            let updating = Request {
                state: OrbState::Updating,
                task: None,
                family,
                tier: OrbTier::Auto,
                slot: 14.,
                rest: None,
                then_idle: false,
                looping_done: false,
                vanish: false,
                still: false,
            };
            let kept = Request { state, ..updating };
            let vanishing = Request {
                vanish: true,
                ..kept
            };
            let (mut stays, mut leaves) = (Track::new(&updating, 0.), Track::new(&updating, 0.));
            stays.frame(&updating, 0., &inks);
            leaves.frame(&updating, 0., &inks);
            let ends = FRAME + gone;
            let mut now = 0.;
            while now + FRAME < ends {
                now += FRAME;
                let seen = most_seen(leaves.frame(&vanishing, now, &inks));
                stays.frame(&kept, now, &inks);
                if now < ends - VANISHING {
                    assert!(
                        seen > 0.3,
                        "{family:?} {state:?} faded {now:.2} s in, before it vanishes"
                    );
                }
            }
            assert!(
                most_seen(leaves.frame(&vanishing, ends, &inks)) < 1e-6,
                "{family:?} {state:?} still shows when its app removes it"
            );
            assert!(
                most_seen(stays.frame(&kept, ends, &inks)) > 0.3,
                "{family:?} {state:?} kept on a setup step faded out"
            );
        }
    }
}

fn spots(drawn: &Prims) -> usize {
    let mut seen: Vec<(i64, i64)> = drawn
        .dots
        .iter()
        .filter(|d| d.a * f64::from(d.ink.a) > 0.05)
        .map(|d| (d.x.round() as i64, d.y.round() as i64))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

#[test]
fn a_dots_update_morphs_onto_its_whole_mark_rather_than_one_point() {
    let inks = Inks::from_theme(&derive_theme(&DEFAULT_APPEARANCE));
    for state in [OrbState::Updated, OrbState::UpdateFailed] {
        let updating = Request {
            state: OrbState::Updating,
            task: None,
            family: OrbFamily::Dots,
            tier: OrbTier::Auto,
            slot: 34.,
            rest: None,
            then_idle: false,
            looping_done: false,
            vanish: false,
            still: false,
        };
        let ending = Request { state, ..updating };
        let mut track = Track::new(&updating, 0.);
        track.frame(&updating, 0., &inks);
        let mut now = 0.;
        while now < MORPH * 0.95 {
            now += FRAME;
            track.frame(&ending, now, &inks);
        }
        let landing = spots(track.frame(&ending, now, &inks));
        let landed = spots(track.frame(&ending, now + MORPH, &inks));
        assert!(
            landing * 10 >= landed * 8,
            "Dots {state:?} lands on {landing} spots just before its morph ends, then shows {landed}"
        );
    }
}
