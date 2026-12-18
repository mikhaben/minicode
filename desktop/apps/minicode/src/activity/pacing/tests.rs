use super::*;

#[test]
fn a_burst_of_steps_enters_one_after_another_and_faster_as_the_queue_backs_up() {
    let now = Instant::now();
    let mut arrivals = Arrivals::default();
    let burst = (0..8)
        .map(|_| arrivals.queue("phase", now))
        .collect::<Vec<_>>();
    let paces = burst
        .iter()
        .map(|arrival| arrival.pace.as_millis())
        .collect::<Vec<_>>();
    assert_eq!(paces, [480, 480, 480, 258, 160, 160, 160, 160]);
    assert_eq!(burst[0].start, now);
    for pair in burst.windows(2) {
        assert_eq!(pair[1].start, pair[0].start + pair[0].pace);
    }
    assert_eq!(
        arrivals.queue("another phase", now).start,
        now,
        "each phase queues on its own"
    );
}

#[test]
fn an_arriving_step_opens_its_slot_then_grows_its_spine_then_draws_its_branch_then_shows_its_row() {
    let now = Instant::now();
    let mut arrivals = Arrivals::default();
    let step = arrivals.queue("phase", now);
    let at = |share: f32| step.beat(now + step.pace.mul_f32(share));
    let between = |value: f32| value > 0. && value < 1.;
    let opening = at(0.1);
    assert!(between(opening.height), "the slot opens first");
    assert_eq!(
        (opening.rail.spine, opening.rail.branch, opening.opacity),
        (0., 0., 0.)
    );
    let spine = at(0.22);
    assert!(between(spine.rail.spine), "then the spine grows");
    assert_eq!((spine.rail.branch, spine.opacity), (0., 0.));
    let branch = at(0.4);
    assert_eq!(branch.rail.spine, 1.);
    assert!(between(branch.rail.branch), "then the branch draws");
    assert_eq!(branch.opacity, 0.);
    let row = at(0.7);
    assert_eq!(row.rail.branch, 1.);
    assert!(
        between(row.opacity) && row.rise > 0.,
        "then the row rises in"
    );
    let done = at(1.);
    assert_eq!((done.height, done.opacity, done.rise), (1., 1., 0.));
    assert_eq!(done.rail, Rail::WHOLE);
}

#[test]
fn the_step_above_keeps_a_short_spine_until_the_next_steps_turn_then_lengthens_it() {
    let now = Instant::now();
    let mut arrivals = Arrivals::default();
    let first = arrivals.queue("phase", now);
    let second = arrivals.queue("phase", now);
    let above = Entering::new(None, Some(second.clone()));
    assert_eq!(
        above.beat(now).rail.tail,
        0.,
        "the next step is still waiting"
    );
    let lengthening = above
        .beat(second.start + second.pace.mul_f32(0.15))
        .rail
        .tail;
    assert!(lengthening > 0. && lengthening < 1., "{lengthening}");
    assert_eq!(
        above
            .beat(second.start + second.pace.mul_f32(0.3))
            .rail
            .tail,
        1.
    );
    assert!(above.moving(now) && !above.moving(second.start + second.pace));
    assert_eq!(second.start, first.start + first.pace);
}
