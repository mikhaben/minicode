use std::time::Instant;

use gpui::{Pixels, px};
use minicode_ui::reorder::drag::{Drop, LIFT, ListDrag};
use minicode_ui::reorder::{MAKE_ROOM, Span};

const ROW: f32 = 30.;

type Rows = Vec<(&'static str, Span)>;

fn span(index: usize) -> Span {
    let top = index as f32 * ROW;
    Span {
        top,
        bottom: top + ROW,
    }
}

fn rows(keys: &[&'static str]) -> Rows {
    keys.iter()
        .enumerate()
        .map(|(index, key)| (*key, span(index)))
        .collect()
}

fn center(index: usize) -> Pixels {
    px(index as f32 * ROW + ROW / 2.)
}

fn offsets(drag: &ListDrag<&'static str>, keys: &[&'static str], now: Instant) -> Vec<Pixels> {
    keys.iter().map(|key| drag.offset(key, now)).collect()
}

#[test]
fn a_press_without_movement_drops_nothing_and_moves_no_row() {
    let keys = ["r1", "r2", "r3"];
    let mut drag = ListDrag::new();
    let now = Instant::now();
    drag.press("r1", center(0), &rows(&keys));
    assert!(
        !drag.moved(center(0) + LIFT, now),
        "a move of LIFT stays a press"
    );
    assert_eq!(drag.lifted(), None);
    assert_eq!(drag.held(), None);
    assert_eq!(offsets(&drag, &keys, now), [px(0.); 3]);
    assert_eq!(drag.release(now), None);
    assert!(!drag.shifted());
}

#[test]
fn the_last_row_held_above_the_first_drops_before_it() {
    let keys = ["r1", "r2", "r3"];
    let mut drag = ListDrag::new();
    let now = Instant::now();
    drag.press("r3", center(2), &rows(&keys));
    assert!(drag.moved(px(5.), now));
    assert_eq!(drag.lifted(), Some(&"r3"));
    assert_eq!(drag.slot(), Some((2, 0)));
    assert_eq!(
        keys.map(|key| drag.target(&key)),
        [px(ROW), px(ROW), px(-2. * ROW)],
        "r1 and r2 make room and r3's placeholder takes r1's slot"
    );
    assert_eq!(
        drag.release(now),
        Some(Drop {
            key: "r3",
            before: Some("r1"),
        })
    );
    assert_eq!(drag.lifted(), None);
}

#[test]
fn the_first_row_held_below_the_last_drops_at_the_end() {
    let keys = ["r1", "r2", "r3"];
    let mut drag = ListDrag::new();
    let now = Instant::now();
    drag.press("r1", center(0), &rows(&keys));
    assert!(drag.moved(px(200.), now));
    assert_eq!(drag.slot(), Some((0, 2)));
    assert_eq!(
        drag.held(),
        Some(px(2. * ROW)),
        "the held row stops at the list's end"
    );
    assert_eq!(
        drag.release(now),
        Some(Drop {
            key: "r1",
            before: None,
        })
    );
}

#[test]
fn cancelling_mid_drag_settles_every_row_home_over_make_room() {
    let keys = ["r1", "r2", "r3"];
    let mut drag = ListDrag::new();
    let start = Instant::now();
    drag.press("r1", center(0), &rows(&keys));
    assert!(drag.moved(center(2), start));
    let mid = start + MAKE_ROOM.duration / 2;
    let drawn = offsets(&drag, &keys, mid);
    assert!(drawn[1] < px(0.) && drawn[2] < px(0.), "{drawn:?}");
    drag.cancel(mid);
    assert_eq!(drag.lifted(), None);
    assert_eq!(
        drag.offset(&"r1", mid),
        px(2. * ROW),
        "the lifted row starts home from where it was held"
    );
    assert_eq!(drag.offset(&"r2", mid), drawn[1], "no jump on cancel");
    let done = mid + MAKE_ROOM.duration;
    assert_eq!(offsets(&drag, &keys, done), [px(0.); 3]);
    drag.settle(done);
    assert!(!drag.shifted());
}

#[test]
fn a_row_left_out_of_the_movable_rows_never_shifts_and_is_never_a_before() {
    let movable = vec![("r1", span(0)), ("r3", span(2))];
    let mut drag = ListDrag::new();
    let now = Instant::now();
    drag.press("pinned", center(1), &movable);
    assert!(
        !drag.moved(px(200.), now),
        "a row outside the rows never lifts"
    );
    drag.press("r3", center(2), &movable);
    assert!(drag.moved(px(10.), now));
    assert_eq!(drag.slot(), Some((1, 0)));
    assert_eq!(drag.target(&"pinned"), px(0.));
    assert_eq!(drag.offset(&"pinned", now), px(0.));
    assert_eq!(
        drag.release(now),
        Some(Drop {
            key: "r3",
            before: Some("r1"),
        })
    );
    drag.press("r1", center(0), &movable);
    assert!(drag.moved(px(85.), now));
    assert_eq!(drag.target(&"pinned"), px(0.));
    assert_eq!(
        drag.release(now),
        Some(Drop {
            key: "r1",
            before: None,
        })
    );
    assert_eq!(drag.offset(&"pinned", now), px(0.));
}

#[test]
fn a_retarget_keeps_the_lift_until_its_row_leaves_the_rows() {
    let mut drag = ListDrag::new();
    let now = Instant::now();
    drag.press("r2", center(1), &rows(&["r1", "r2", "r3"]));
    assert!(drag.moved(center(2), now));
    drag.retarget(&rows(&["r2", "r3"]));
    assert_eq!(
        drag.lifted(),
        Some(&"r2"),
        "an unrelated update keeps the lift"
    );
    assert!(drag.moved(px(50.), now));
    assert_eq!(drag.slot(), Some((0, 1)));
    assert_eq!(
        drag.offset(&"r1", now),
        px(0.),
        "a row that left stops shifting"
    );
    drag.retarget(&rows(&["r3"]));
    assert_eq!(drag.lifted(), None, "the lifted row left the rows");
    assert_eq!(drag.release(now), None);
    assert!(!drag.shifted());
}

#[test]
fn a_paused_lift_rests_every_row_and_drops_nothing() {
    let keys = ["r1", "r2", "r3"];
    let mut drag = ListDrag::new();
    let now = Instant::now();
    drag.press("r1", center(0), &rows(&keys));
    assert!(drag.moved(center(2), now));
    assert_eq!(drag.slot(), Some((0, 2)));
    drag.pause(true);
    assert!(drag.moved(center(2), now));
    assert_eq!(drag.slot(), Some((0, 0)));
    assert_eq!(keys.map(|key| drag.target(&key)), [px(0.); 3]);
    assert_eq!(
        drag.held(),
        Some(px(2. * ROW)),
        "the row still follows the pointer"
    );
    assert_eq!(drag.release(now), None);
}
