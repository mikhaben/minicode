use super::*;
use minicode_app_core::testing::{MachineFixture as Fixture, until};
use gpui::{IntoElement, Render, TestAppContext, div};
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
use std::cell::Cell;

struct Reader {
    watch: Option<Binding>,
    changed: Rc<Cell<usize>>,
}

impl Reader {
    fn new(machine: &Machine, path: &str, cx: &mut Context<Self>) -> Self {
        Self {
            watch: Some(follow(machine, path, cx, |reader, _| {
                reader.changed.set(reader.changed.get() + 1);
            })),
            changed: Rc::new(Cell::new(0)),
        }
    }
}

impl Render for Reader {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn write(fixture: &Fixture, path: &str, content: &str) {
    fixture.faults().call::<FilesWriteText>(WriteTextParams {
        path: path.into(),
        content: content.into(),
        expected: None,
    });
}

#[gpui::test]
fn queued_nudges_share_mtimes_and_invalidation_never_notifies_twice(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let paths = [
        "/Users/demo/code/minicode/watch-first.txt".to_owned(),
        "/Users/demo/code/minicode/watch-second.txt".to_owned(),
        "/Users/demo/code/minicode/watch-released.txt".to_owned(),
    ];
    for path in &paths {
        write(&fixture, path, "initial");
    }
    let mut readers = paths
        .iter()
        .map(|path| cx.new(|cx| Reader::new(&fixture.machine, path, cx)))
        .collect::<Vec<_>>();
    let counts = readers
        .iter()
        .map(|reader| reader.read_with(cx, |reader, _| reader.changed.clone()))
        .collect::<Vec<_>>();
    let source = cx.update(|cx| source(&fixture.machine, cx));
    until(cx, "all first observations reach their consumers", |cx| {
        counts.iter().all(|count| count.get() == 1) && source.read(cx).reading.is_none()
    });
    let before = fixture.calls("files.stat").len();
    faults.send(serde_json::json!({"action":"hold","method":"files.stat"}));
    cx.update(|cx| nudge(&fixture.machine, Some(&paths[..1]), cx));
    until(cx, "the first nudge is in flight", |_| {
        fixture.calls("files.stat").len() == before + 1
    });
    cx.update(|cx| {
        nudge(&fixture.machine, Some(&paths[1..]), cx);
        nudge(&fixture.machine, Some(&paths[..2]), cx);
        nudge(&fixture.machine, None, cx);
    });
    drop(readers.pop());
    faults.send(serde_json::json!({"action":"release","method":"files.stat"}));
    until(cx, "one all-path follow-up settles", |cx| {
        fixture.calls("files.stat").len() == before + 2 && source.read(cx).reading.is_none()
    });
    assert_eq!(
        fixture
            .calls("files.stat")
            .last()
            .expect("the queued all-path stat")["params"]["paths"],
        serde_json::json!(&paths[..2]),
        "queued all replaces partial nudges and excludes released readers"
    );
    assert!(counts.iter().all(|count| count.get() == 1));
    let before = fixture.calls("files.stat").len();
    cx.update(|cx| invalidate(&fixture.machine, Some(&[format!("{}/", paths[0])]), cx));
    until(cx, "invalidation notifies and resets the baseline", |cx| {
        counts[0].get() == 2
            && fixture.calls("files.stat").len() == before + 1
            && source.read(cx).reading.is_none()
    });
    assert_eq!(counts[1].get(), 1);
    assert_eq!(counts[0].get(), 2, "the reset stat does not notify again");
    write(&fixture, &paths[0], "our saved content");
    let saved = faults
        .call::<FilesStat>(StatParams {
            paths: vec![paths[0].clone()],
        })
        .files[0]
        .mtime_ms;
    readers[0].update(cx, |reader, cx| {
        sync(
            reader.watch.as_ref().expect("the saved file's hold"),
            &paths[0],
            cx,
        )
    });
    until(
        cx,
        "a save synchronizes the shared mtime without invalidation",
        |cx| source.read(cx).files[0].mtime == Some(saved),
    );
    let before = fixture.calls("files.stat").len();
    cx.update(|cx| nudge(&fixture.machine, None, cx));
    until(cx, "the saved baseline is sampled", |cx| {
        fixture.calls("files.stat").len() == before + 1 && source.read(cx).reading.is_none()
    });
    assert_eq!(counts[0].get(), 2);
    write(&fixture, &paths[0], "an external edit");
    faults.send(serde_json::json!({
        "action":"fail", "method":"files.stat", "times":1,
        "error":minicode_app_core::testing::support::mock_fault::wire_error("io", "synthetic stat failure")
    }));
    let before = fixture.calls("files.stat").len();
    cx.update(|cx| nudge(&fixture.machine, None, cx));
    until(
        cx,
        "a failed stat leaves the shared baseline intact",
        |cx| fixture.calls("files.stat").len() == before + 1 && source.read(cx).reading.is_none(),
    );
    assert_eq!(counts[0].get(), 2);
    cx.update(|cx| nudge(&fixture.machine, None, cx));
    until(cx, "the next nudge delivers the real edit once", |cx| {
        counts[0].get() == 3 && source.read(cx).reading.is_none()
    });
    assert_eq!(counts[1].get(), 1);
    assert_eq!(counts[2].get(), 1);
    drop(readers);
    let before = fixture.calls("files.stat").len();
    cx.update(|cx| nudge(&fixture.machine, None, cx));
    assert!(source.read_with(cx, |source, _| source.files.is_empty()));
    assert_eq!(fixture.calls("files.stat").len(), before);
    let reopened = cx.new(|cx| Reader::new(&fixture.machine, &paths[0], cx));
    until(
        cx,
        "a reopened file reconciles its first stat again",
        |cx| reopened.read(cx).changed.get() == 1,
    );
}

#[gpui::test]
fn two_file_windows_share_a_clock_and_the_last_release_stops_it(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let source = cx.update(|cx| source(&fixture.machine, cx));
    let make = |path: &'static str, window: &mut Window, cx: &mut Context<Reader>| {
        let mut reader = Reader::new(&fixture.machine, path, cx);
        in_window(
            reader.watch.as_mut().expect("the window's file hold"),
            window,
            cx,
        );
        reader
    };
    let (first, first_cx) = cx.add_window_view(|window, cx| {
        make("/Users/demo/code/minicode/first-clock.txt", window, cx)
    });
    let mut first_cx = first_cx.clone();
    until(cx, "the first file's sample settles", |cx| {
        first.read(cx).changed.get() == 1 && source.read(cx).reading.is_none()
    });
    cx.executor().advance_clock(super::super::POLL_INTERVAL / 2);
    let (second, second_cx) = cx.add_window_view(|window, cx| {
        make("/Users/demo/code/minicode/second-clock.txt", window, cx)
    });
    let mut second_cx = second_cx.clone();
    until(cx, "the second file's sample settles", |cx| {
        second.read(cx).changed.get() == 1 && source.read(cx).reading.is_none()
    });
    let before = fixture.calls("files.stat").len();
    cx.executor().advance_clock(super::super::POLL_INTERVAL / 2);
    until(cx, "one shared poll samples both files", |cx| {
        fixture.calls("files.stat").len() == before + 1 && source.read(cx).reading.is_none()
    });
    assert_eq!(
        fixture
            .calls("files.stat")
            .last()
            .expect("the shared-clock stat")["params"]["paths"]
            .as_array()
            .expect("the shared stat paths")
            .len(),
        2
    );
    cx.executor().advance_clock(super::super::POLL_INTERVAL / 2);
    cx.run_until_parked();
    assert_eq!(fixture.calls("files.stat").len(), before + 1);
    first.update(cx, |reader, cx| {
        reader.watch = None;
        cx.notify();
    });
    minicode_launch::testing::render_frame(&mut first_cx);
    cx.executor().advance_clock(super::super::POLL_INTERVAL / 2);
    until(cx, "the remaining window retains the clock phase", |cx| {
        fixture.calls("files.stat").len() == before + 2 && source.read(cx).reading.is_none()
    });
    assert_eq!(
        fixture
            .calls("files.stat")
            .last()
            .expect("the remaining window's stat")["params"]["paths"]
            .as_array()
            .expect("the remaining stat paths")
            .len(),
        1
    );
    second.update(cx, |reader, cx| {
        reader.watch = None;
        cx.notify();
    });
    minicode_launch::testing::render_frame(&mut second_cx);
    cx.executor().advance_clock(super::super::POLL_INTERVAL * 2);
    cx.run_until_parked();
    assert_eq!(fixture.calls("files.stat").len(), before + 2);
}

#[gpui::test]
fn hidden_file_watches_wait_for_visibility_and_restore_one_fresh_sample(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let source = cx.update(|cx| source(&fixture.machine, cx));
    let (reader, cx) = cx.add_window_view(|_, _| Reader {
        watch: None,
        changed: Rc::new(Cell::new(0)),
    });
    cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    faults.send(serde_json::json!({"action":"hold","method":"files.stat"}));
    reader.update_in(cx, |reader, window, cx| {
        reader.watch = Some(follow(
            &fixture.machine,
            "/Users/demo/code/minicode/hidden-watch.txt",
            cx,
            |reader, _| reader.changed.set(reader.changed.get() + 1),
        ));
        in_window(
            reader.watch.as_mut().expect("the hidden window's hold"),
            window,
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        source.read_with(cx, |source, _| source.reading.is_none()),
        "a hidden first hold must not start a request"
    );
    cx.update(|_, cx| nudge(&fixture.machine, None, cx));
    assert!(source.read_with(cx, |source, _| source.reading.is_none()));
    cx.simulate_visibility_change(gpui::WindowVisibility::Visible);
    assert!(
        source.read_with(cx, |source, _| source.reading.is_some()),
        "visible restoration requests a sample without waiting for the clock"
    );
    let calls = || fixture.calls("files.stat").len();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while calls() != 1 {
        cx.run_until_parked();
        assert!(
            std::time::Instant::now() < deadline,
            "the visible sample is sent"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    cx.executor().advance_clock(super::super::POLL_INTERVAL * 2);
    cx.run_until_parked();
    assert!(source.read_with(cx, |source, _| source.queued.is_none()));
    cx.simulate_visibility_change(gpui::WindowVisibility::Visible);
    assert!(source.read_with(cx, |source, _| matches!(source.queued, Some(Request::All))));
    faults.send(serde_json::json!({"action":"release","method":"files.stat"}));
    while source.read_with(cx, |source, _| source.reading.is_some()) || calls() != 2 {
        cx.run_until_parked();
        assert!(
            std::time::Instant::now() < deadline,
            "the fresh restored sample settles"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(reader.read_with(cx, |reader, _| reader.changed.get()), 1);
}

#[gpui::test]
fn file_watches_on_different_machines_never_share_an_mtime(cx: &mut TestAppContext) {
    let first = Fixture::new(cx);
    let second = Fixture::new(cx);
    let path = "/Users/demo/code/minicode/machine-specific-watch.txt";
    write(&first, path, "first machine");
    write(&second, path, "second machine");
    let a = cx.new(|cx| Reader::new(&first.machine, path, cx));
    let b = cx.new(|cx| Reader::new(&second.machine, path, cx));
    let source_a = cx.update(|cx| source(&first.machine, cx));
    let source_b = cx.update(|cx| source(&second.machine, cx));
    until(cx, "both machine-specific samples settle", |cx| {
        a.read(cx).changed.get() == 1
            && b.read(cx).changed.get() == 1
            && source_a.read(cx).reading.is_none()
            && source_b.read(cx).reading.is_none()
    });
    let first_before = first.calls("files.stat").len();
    let second_before = second.calls("files.stat").len();
    write(&first, path, "first machine edited");
    cx.update(|cx| nudge(&first.machine, None, cx));
    until(cx, "only the edited machine reports a change", |cx| {
        a.read(cx).changed.get() == 2 && source_a.read(cx).reading.is_none()
    });
    assert_eq!(b.read_with(cx, |reader, _| reader.changed.get()), 1);
    assert_eq!(first.calls("files.stat").len(), first_before + 1);
    assert_eq!(second.calls("files.stat").len(), second_before);
}
