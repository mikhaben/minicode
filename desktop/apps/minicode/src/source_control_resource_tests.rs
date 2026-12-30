use crate::settings::flow_tests::{Fixture, until};
use gpui::{AppContext, TestAppContext};
use minicode_app_core::resource;
use minicode_source_control::branch_picker::BranchPicker;

struct PollWindow {
    panel: Option<gpui::Entity<minicode_source_control::changes::ChangesPanel>>,
}

impl gpui::Render for PollWindow {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::ParentElement;
        gpui::div().children(self.panel.clone())
    }
}

#[gpui::test]
fn two_changes_windows_share_one_poll_clock_until_the_last_poller_leaves(cx: &mut TestAppContext) {
    use crate::settings::appearance::Preferences;
    use minicode_app_core::resource::INDEX_POLL;
    use minicode_connection::minicode_protocol::HarnessId;
    use minicode_source_control::changes::ChangesPanel;

    let fixture = Fixture::new(cx);
    cx.update(|cx| Preferences::default().apply(cx));
    let cwd = "/synthetic/shared-changes-clock";
    let reads = || {
        fixture
            .calls("git.diffIndex")
            .into_iter()
            .filter(|call| call["params"]["cwd"] == cwd)
            .count()
    };
    let source = cx.update(|cx| resource::index(&fixture.machine, cwd, cx));
    let make = |window: &mut gpui::Window, cx: &mut gpui::Context<PollWindow>| PollWindow {
        panel: Some(cx.new(|cx| {
            ChangesPanel::new(
                fixture.machine.clone(),
                cwd.into(),
                false,
                HarnessId::new("claude"),
                window,
                cx,
            )
        })),
    };
    let (first, first_cx) = cx.add_window_view(make);
    let mut first_cx = first_cx.clone();
    until(cx, "the first index settles", |cx| {
        !source.read(cx).is_reading() && source.read(cx).snapshot.data.is_some()
    });
    assert_eq!(reads(), 1);
    cx.executor().advance_clock(INDEX_POLL / 2);
    let (second, second_cx) = cx.add_window_view(make);
    let mut second_cx = second_cx.clone();
    cx.run_until_parked();
    assert_eq!(reads(), 1, "another subscriber shares the cached index");
    cx.executor().advance_clock(INDEX_POLL / 2);
    until(cx, "the first poll settles", |cx| {
        reads() == 2 && !source.read(cx).is_reading()
    });
    cx.executor().advance_clock(INDEX_POLL / 2);
    cx.run_until_parked();
    until(cx, "any second-window read settles", |cx| {
        !source.read(cx).is_reading()
    });
    assert_eq!(
        reads(),
        2,
        "the offset window must not start its own poll clock"
    );
    first.update(cx, |window, cx| {
        window.panel = None;
        cx.notify();
    });
    minicode_launch::testing::render_frame(&mut first_cx);
    cx.executor().advance_clock(INDEX_POLL / 2);
    until(cx, "the remaining window keeps the shared clock", |cx| {
        reads() == 3 && !source.read(cx).is_reading()
    });
    second.update(cx, |window, cx| {
        window.panel = None;
        cx.notify();
    });
    minicode_launch::testing::render_frame(&mut second_cx);
    cx.executor().advance_clock(INDEX_POLL * 2);
    cx.run_until_parked();
    assert_eq!(
        reads(),
        3,
        "the final release stops polling cached resources"
    );
}

#[gpui::test]
fn branch_readers_share_an_inflight_read_and_reopen_from_the_last_snapshot(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    faults.send(serde_json::json!({ "action": "hold", "method": "git.branches" }));
    let first = cx.new(|cx| {
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    let second = cx.new(|cx| {
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    cx.run_until_parked();
    faults.send(serde_json::json!({ "action": "release", "method": "git.branches" }));
    until(cx, "both branch readers settle", |cx| {
        first.read(cx).branches().is_some() && second.read(cx).branches().is_some()
    });
    assert_eq!(
        fixture.calls("git.branches").len(),
        1,
        "one checkout has one shared read"
    );
    drop(first);
    drop(second);
    faults.send(serde_json::json!({ "action": "hold", "method": "git.branches" }));
    let reopened = cx.new(|cx| {
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    assert!(
        reopened.read_with(cx, |picker, _| picker.branches().is_some()),
        "a held revalidation must not erase the last snapshot on remount"
    );
    let elsewhere =
        cx.new(|cx| BranchPicker::new(fixture.machine.clone(), "/unrelated-checkout".into(), cx));
    assert!(
        elsewhere.read_with(cx, |picker, _| picker.branches().is_none()),
        "another checkout must not inherit this listing"
    );
    faults.send(serde_json::json!({ "action": "release", "method": "git.branches" }));
}

struct Badge {
    stats: Option<minicode_connection::minicode_protocol::git::GitDiffStats>,
    binding: Option<resource::Binding<minicode_connection::minicode_protocol::git::GitDiffStats>>,
}

#[gpui::test]
fn an_explorer_first_index_keeps_sync_metadata_for_later_changes_readers(cx: &mut TestAppContext) {
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
    let fixture = Fixture::new(cx);
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::field::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (tree, cx) = cx.add_window_view(|window, cx| {
        minicode_files::tree::FileTree::new(fixture.machine.clone(), true, window, cx)
    });
    tree.update(cx, |tree, cx| {
        tree.set_root("/Users/demo/code/minicode", None, cx)
    });
    until(cx, "the Explorer sends its index read", |_| {
        !fixture.calls("git.diffIndex").is_empty()
    });
    let panel = cx.update(|window, cx| {
        cx.new(|cx| {
            minicode_source_control::changes::ChangesPanel::new(
                fixture.machine.clone(),
                "/Users/demo/code/minicode".into(),
                false,
                minicode_connection::minicode_protocol::HarnessId::new("claude"),
                window,
                cx,
            )
        })
    });
    until(cx, "the changes reader has its shared index", |cx| {
        panel.read(cx).index().is_some()
    });
    assert!(
        fixture
            .calls("git.diffIndex")
            .iter()
            .all(|call| call["params"]["sync"].as_bool() != Some(false)),
        "the shared index must not suppress remote/upstream/ahead counts for a later Changes reader"
    );
    assert_eq!(
        panel
            .read_with(cx, |panel, _| panel
                .index()
                .and_then(|index| index.sync.remote.clone()))
            .as_deref(),
        Some("origin")
    );
}

fn badge(machine: &crate::machine::Machine, cx: &mut gpui::Context<Badge>) -> Badge {
    use minicode_connection::minicode_protocol::git::{GitCwdParams, GitDiffStatsMethod};
    let source = resource::method::<GitDiffStatsMethod>(
        machine,
        "/Users/demo/code/minicode",
        GitCwdParams {
            cwd: "/Users/demo/code/minicode".into(),
        },
        cx,
    );
    let stats = source.read(cx).snapshot.data.clone();
    let mut badge = Badge {
        stats,
        binding: None,
    };
    resource::follow(
        &mut badge.binding,
        source,
        |badge, snapshot, cx| {
            badge.stats = snapshot.data.clone();
            cx.notify();
        },
        cx,
    );
    badge
}

#[gpui::test]
fn a_complete_index_seed_beats_the_old_badge_read_and_survives_its_last_hold(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::git::GitDiffStats;
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    faults.send(serde_json::json!({ "action": "hold", "method": "git.diffStats" }));
    let first = cx.new(|cx| badge(&fixture.machine, cx));
    let second = cx.new(|cx| badge(&fixture.machine, cx));
    until(cx, "badge read is on the wire", |_| {
        fixture.calls("git.diffStats").len() == 1
    });
    let source = first.read_with(cx, |badge, _| {
        badge
            .binding
            .as_ref()
            .expect("badge holds source")
            .source
            .clone()
    });
    let seeded = GitDiffStats {
        files: 3,
        additions: 7,
        deletions: 2,
    };
    source.update(cx, |resource, cx| resource.seed(seeded.clone(), cx));
    faults.send(serde_json::json!({ "action": "release", "method": "git.diffStats" }));
    until(cx, "older badge read finishes", |cx| {
        !source.read(cx).is_reading()
    });
    assert_eq!(
        first.read_with(cx, |badge, _| badge.stats.clone()),
        Some(seeded.clone())
    );
    assert_eq!(
        second.read_with(cx, |badge, _| badge.stats.clone()),
        Some(seeded.clone())
    );
    drop(first);
    drop(second);
    cx.update(|cx| resource::refresh(&fixture.machine, "/Users/demo/code/minicode", false, cx));
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("git.diffStats").len(),
        1,
        "released holds do not listen to writes"
    );
    let reopened = cx.new(|cx| badge(&fixture.machine, cx));
    assert_eq!(
        reopened.read_with(cx, |badge, _| badge.stats.clone()),
        Some(seeded)
    );
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("git.diffStats").len(),
        1,
        "a cached badge retains its 30 second freshness on remount"
    );
}

#[gpui::test]
fn app_hooks_register_the_file_watch_invalidator(cx: &mut TestAppContext) {
    assert!(!cx.read(resource::has_file_watch_invalidator));
    cx.update(crate::app::install_app_hooks);
    assert!(cx.read(resource::has_file_watch_invalidator));
}

#[gpui::test]
fn an_index_change_invalidates_shared_file_watches_for_changed_paths(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::git::{
        GitChangedFile, GitDiffIndex, GitFileStatus, GitSync,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    struct Watcher {
        _watch: minicode_files::watch::shared::Binding,
        changed: Rc<Cell<usize>>,
    }

    let fixture = Fixture::new(cx);
    let cwd = "/Users/demo/code/minicode";
    let path = format!("{cwd}/watched-by-index.txt");
    let watcher = cx.new(|cx| {
        let changed = Rc::new(Cell::new(0));
        let watch = minicode_files::watch::shared::follow(
            &fixture.machine,
            &path,
            cx,
            |watcher: &mut Watcher, _| watcher.changed.set(watcher.changed.get() + 1),
        );
        Watcher {
            _watch: watch,
            changed,
        }
    });
    let changed = watcher.read_with(cx, |watcher, _| watcher.changed.clone());
    until(cx, "initial file watch settles", |_| changed.get() >= 1);
    let before = changed.get();

    let source = cx.update(|cx| resource::index(&fixture.machine, cwd, cx));
    let base = GitDiffIndex {
        branch: Some("main".into()),
        head: None,
        files: vec![GitChangedFile {
            path: path.clone(),
            relative: "watched-by-index.txt".into(),
            status: GitFileStatus::Modified,
            additions: 1,
            deletions: 0,
            staged: false,
            unstaged: true,
        }],
        additions: 1,
        deletions: 0,
        truncated: false,
        total: 1,
        staged_total: 0,
        unstaged_total: 1,
        sync: GitSync::default(),
    };
    let next = GitDiffIndex {
        files: vec![GitChangedFile {
            additions: 2,
            ..base.files[0].clone()
        }],
        additions: 2,
        ..base.clone()
    };
    source.update(cx, |resource, cx| resource.seed(base, cx));
    assert_eq!(changed.get(), before);
    source.update(cx, |resource, cx| resource.seed(next, cx));
    assert_eq!(changed.get(), before + 1);
    drop(watcher);
}
