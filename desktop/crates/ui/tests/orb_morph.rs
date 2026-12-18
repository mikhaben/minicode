use std::time::Duration;

use gpui::{Context, IntoElement, ParentElement, Render, TestAppContext, Window, div, px};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{
    HOLD, Inks, MORPH, Orb, OrbColors, OrbFamily, OrbMotion, OrbPalette, OrbPaletteMode, OrbState,
    OrbStatusColors, OrbTier, Prims, Request, TaskMark, Track, prims_for,
};

fn inks_with(mode: OrbPaletteMode, status: OrbStatusColors, colors: OrbColors) -> Inks {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    Inks::for_palette(&theme, OrbPalette::new(mode, status, colors))
}

fn req(
    family: OrbFamily,
    tier: OrbTier,
    slot: f64,
    state: OrbState,
    task: Option<TaskMark>,
) -> Request {
    Request {
        state,
        task,
        family,
        tier,
        slot,
        rest: None,
        then_idle: false,
        looping_done: false,
        vanish: false,
        still: false,
    }
}

fn has_geometry(p: &Prims) -> bool {
    !p.dots.is_empty() || !p.strokes.is_empty() || !p.tris.is_empty()
}

#[test]
fn all_four_families_morph_smoothly_in_3d_and_2d_including_todo_transitions_and_retarget() {
    let inks = inks_with(
        OrbPaletteMode::Full,
        OrbStatusColors::Special,
        OrbColors::DEFAULT,
    );
    for family in OrbFamily::ALL {
        for (tier, slot) in [(OrbTier::Large, 25.5), (OrbTier::Flat, 16.)] {
            let start_req = req(family, tier, slot, OrbState::Working, None);
            let done_req = req(family, tier, slot, OrbState::Done, None);
            let mut track = Track::new(&start_req, 10.);
            let before = track.frame(&start_req, 10.2, &inks).clone();
            assert!(!track.morphing());
            assert!(has_geometry(&before), "{family:?} {tier:?} before");

            let t_begin = 10.25;
            let begin = track.frame(&done_req, t_begin, &inks).clone();
            assert!(
                track.morphing(),
                "{family:?} {tier:?} starts morphing at begin"
            );
            let t_mid = t_begin + MORPH * 0.5;
            let mid = track.frame(&done_req, t_mid, &inks).clone();
            assert!(
                track.morphing(),
                "{family:?} {tier:?} still morphing at half"
            );
            let target = prims_for(
                family,
                OrbMotion::State(OrbState::Done),
                tier,
                slot,
                t_mid,
                t_mid - t_begin,
                &inks,
            );
            assert!(has_geometry(&mid), "{family:?} {tier:?} mid morph");
            assert_ne!(mid, begin, "{family:?} {tier:?} progresses past begin");
            assert_ne!(
                mid, target,
                "{family:?} {tier:?} blends instead of snapping"
            );

            let settled = track
                .frame(&done_req, t_begin + MORPH + 0.05, &inks)
                .clone();
            assert!(
                !track.morphing(),
                "{family:?} {tier:?} finishes after MORPH"
            );
            assert!(has_geometry(&settled), "{family:?} {tier:?} settled");

            let pending = req(
                family,
                OrbTier::Flat,
                16.,
                OrbState::Idle,
                Some(TaskMark::Pending),
            );
            let working = req(
                family,
                OrbTier::Flat,
                16.,
                OrbState::Working,
                Some(TaskMark::Working),
            );
            let completed = req(
                family,
                OrbTier::Flat,
                16.,
                OrbState::Done,
                Some(TaskMark::Completed),
            );
            let mut task_track = Track::new(&pending, 20.);
            task_track.frame(&pending, 20.1, &inks);

            let t_work = 20.15;
            task_track.frame(&working, t_work, &inks);
            assert!(task_track.morphing());
            let work_mid = task_track
                .frame(&working, t_work + MORPH * 0.4, &inks)
                .clone();
            assert!(has_geometry(&work_mid), "{family:?} task pending->working");

            let t_retarget = t_work + MORPH * 0.4 + 0.02;
            let retarget_begin = task_track.frame(&completed, t_retarget, &inks).clone();
            assert!(task_track.morphing(), "{family:?} retarget stays morphing");
            let t_retarget_mid = t_retarget + MORPH * 0.5;
            let retarget_mid = task_track.frame(&completed, t_retarget_mid, &inks).clone();
            assert!(
                task_track.morphing(),
                "{family:?} retarget mid still morphing"
            );
            let raw_completed = prims_for(
                family,
                OrbMotion::State(OrbState::Done),
                OrbTier::Flat,
                16.,
                t_retarget_mid,
                t_retarget_mid - t_retarget,
                &inks,
            );
            assert!(
                has_geometry(&retarget_mid),
                "{family:?} mid-transition retarget"
            );
            assert_ne!(
                retarget_mid, retarget_begin,
                "{family:?} retarget progresses"
            );
            assert_ne!(
                retarget_mid, raw_completed,
                "{family:?} mid-transition retarget blends from current frame without snapping"
            );
            task_track.frame(&completed, t_retarget + MORPH + 0.05, &inks);
            assert!(
                !task_track.morphing(),
                "{family:?} retarget finishes after MORPH"
            );
        }
    }
}

#[test]
fn mixed_geometry_facets_morph_reduced_motion_snaps_palette_updates_and_hold_persists() {
    let mono = inks_with(
        OrbPaletteMode::Monochrome,
        OrbStatusColors::Special,
        OrbColors::DEFAULT,
    );
    let full = inks_with(
        OrbPaletteMode::Full,
        OrbStatusColors::Special,
        OrbColors::DEFAULT,
    );
    let lattice_facets = req(
        OrbFamily::Lattice,
        OrbTier::Flat,
        16.,
        OrbState::Thinking,
        None,
    );
    let matrix_dots = req(
        OrbFamily::Matrix,
        OrbTier::Flat,
        16.,
        OrbState::Working,
        None,
    );
    let mut track = Track::new(&lattice_facets, 1.);
    let start = track.frame(&lattice_facets, 1.1, &full).clone();
    let start_tri_a = start.tris.iter().map(|tr| tr.a).fold(0., f64::max);
    assert!(
        start_tri_a > 0.1,
        "Lattice flat Thinking has visible facets"
    );

    let t_begin = 1.15;
    track.frame(&matrix_dots, t_begin, &full);
    assert!(track.morphing());
    let mid = track
        .frame(&matrix_dots, t_begin + MORPH * 0.5, &full)
        .clone();
    assert!(track.morphing());
    let mid_tri_a = mid.tris.iter().map(|tr| tr.a).fold(0., f64::max);
    assert!(
        mid_tri_a > 0.01 && mid_tri_a < start_tri_a,
        "facets fade smoothly mid-morph: start {start_tri_a}, mid {mid_tri_a}"
    );
    assert!(!mid.dots.is_empty(), "target dots blend in during morph");

    for step in 1..=6 {
        let now = t_begin + MORPH * (0.5 + step as f64 * 0.08);
        let frame = track.frame(&matrix_dots, now, &full);
        assert!(
            has_geometry(frame),
            "changing geometry frame {step} stays valid"
        );
    }
    let after = track
        .frame(&matrix_dots, t_begin + MORPH + 0.05, &full)
        .clone();
    assert!(!track.morphing());
    assert!(after.tris.is_empty(), "facets clear once morph finishes");

    let live_mono = track.frame(&matrix_dots, 2.0, &mono).clone();
    let live_full = track.frame(&matrix_dots, 2.0, &full).clone();
    assert_ne!(
        live_mono, live_full,
        "palette change updates rendered inks immediately without stale visuals"
    );

    let still_from = Request {
        still: true,
        ..lattice_facets
    };
    let still_to = Request {
        still: true,
        ..matrix_dots
    };
    let mut still_track = Track::new(&still_from, 5.);
    still_track.frame(&still_from, 5.1, &full);
    let snapped = still_track.frame(&still_to, 5.12, &full).clone();
    assert!(!still_track.morphing());
    assert!(
        snapped.tris.is_empty(),
        "reduced motion snaps immediately with no morph lag"
    );

    let mut hold_req = req(
        OrbFamily::Lattice,
        OrbTier::Large,
        25.5,
        OrbState::Done,
        None,
    );
    hold_req.then_idle = true;
    let mut hold_track = Track::new(&hold_req, 30.);
    hold_track.frame(&hold_req, 30. + HOLD - 0.1, &full);
    assert_eq!(hold_track.state(), OrbState::Done);
    hold_track.frame(&hold_req, 30. + HOLD + 0.1, &full);
    assert_eq!(hold_track.state(), OrbState::Idle);
}

struct TaskTransitionView {
    mark: TaskMark,
}

impl Render for TaskTransitionView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(
            Orb::task("task-item-0-orb", self.mark)
                .family(OrbFamily::Lattice)
                .size(px(16.)),
        )
    }
}

#[gpui::test]
fn retained_task_key_delivers_transitions_to_same_track_and_morphs(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (view, cx) = cx.add_window_view(|_, _| TaskTransitionView {
        mark: TaskMark::Pending,
    });
    cx.run_until_parked();
    assert!(
        !cx.update(|_, cx| minicode_ui::motion::running(cx)),
        "settled pending task asks for no frames"
    );
    view.update(cx, |view, cx| {
        view.mark = TaskMark::Working;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        cx.update(|_, cx| minicode_ui::motion::running(cx)),
        "retained key switches to working and runs animation"
    );
    cx.executor().advance_clock(Duration::from_millis(80));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.mark = TaskMark::Completed;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        cx.update(|_, cx| minicode_ui::motion::running(cx)),
        "retained key morphs into completed state before settling"
    );
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert!(
        !cx.update(|_, cx| minicode_ui::motion::running(cx)),
        "completed task settles and stops ticking while staying checked"
    );
}
