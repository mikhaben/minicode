use super::*;
use gpui::{AppContext, TestAppContext, VisualTestContext};
use minicode_app_core::testing::controls::press;

struct Host(Entity<BackgroundNotices>);
impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = self.0.read(cx).visible(cx);
        div()
            .w(px(340.))
            .when(visible, |host| host.child(self.0.clone()))
            .child(hidden_work(false, window, cx))
    }
}

fn host(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        cx.set_reduce_motion(true);
    });
    let notice = cx.new(BackgroundNotices::new);
    let (_, cx) = cx.add_window_view(|_, cx| {
        cx.observe(&notice, |_, _, cx| cx.notify()).detach();
        Host(notice)
    });
    cx.simulate_a11y_activation();
    cx
}

fn names(cx: &mut VisualTestContext) -> Vec<String> {
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .controls()
            .into_iter()
            .map(|control| control.name)
            .collect()
    })
}

#[gpui::test]
fn hidden_work_waits_in_the_sidebar_and_comes_back_when_asked_or_when_it_fails(
    cx: &mut TestAppContext,
) {
    let cx = host(cx);
    let id = cx.update(|_, cx| {
        background::start(
            Work::new("Removing worktrees").progress(Progress::Counted { done: 7, total: 19 }),
            cx,
        )
    });
    let hidden = "Removing worktrees, 7 of 19".to_owned();
    let hide: &str = format!("background-{id:?}-dismiss").leak();
    let show: &str = format!("hidden-work-{id:?}").leak();
    assert!(names(cx).contains(&"7 of 19".to_owned()));
    press(cx, hide);
    let shown = names(cx);
    assert!(shown.contains(&hidden), "{shown:?}");
    assert!(!shown.contains(&"7 of 19".to_owned()), "{shown:?}");
    press(cx, show);
    let shown = names(cx);
    assert!(shown.contains(&"7 of 19".to_owned()), "{shown:?}");
    assert!(!shown.contains(&hidden), "{shown:?}");
    press(cx, hide);
    cx.update(|_, cx| background::fail(id, "Couldn’t remove worktrees", "Machine offline", cx));
    let shown = names(cx);
    assert!(shown.contains(&"Couldn’t remove worktrees".to_owned()));
    assert!(!shown.contains(&hidden), "{shown:?}");
}

#[gpui::test]
fn stop_is_offered_once_while_work_runs(cx: &mut TestAppContext) {
    let cx = host(cx);
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = asked.clone();
    let id = cx.update(|_, cx| {
        background::start(
            Work::new("Removing worktrees").stop(move |_| seen.set(seen.get() + 1)),
            cx,
        )
    });
    names(cx);
    press(cx, format!("background-stop-{id:?}").leak());
    press(cx, format!("background-stop-{id:?}").leak());
    assert_eq!(asked.get(), 1);
    assert!(names(cx).contains(&"Stopping…".to_owned()));
}

struct Shown;
impl Render for Shown {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let notice = window.use_state(cx, |_, cx| BackgroundNotices::new(cx));
        div()
            .size_full()
            .p(px(24.))
            .bg(theme.bg)
            .text_color(theme.text)
            .child(div().w(px(340.)).child(notice))
            .child(
                div()
                    .mt(px(24.))
                    .w(px(240.))
                    .child(hidden_work(false, window, cx)),
            )
    }
}

#[test]
#[ignore = "off-screen captures of background work running and ended; BACKGROUND_CAPTURE_OUT names the output directory"]
fn capture_background_work() {
    let out = std::path::PathBuf::from(
        std::env::var_os("BACKGROUND_CAPTURE_OUT").expect("capture output"),
    );
    std::fs::create_dir_all(&out).expect("capture folder");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    let data = tempfile::tempdir().expect("isolated preferences");
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let works = capture.app().update(|cx| {
        [
            Work::new("Removing worktrees")
                .progress(Progress::Counted { done: 7, total: 19 })
                .stop(|_| {}),
            Work::new("Downloading voice model")
                .progress(Progress::Bytes {
                    done: 412_000_000,
                    total: 1_100_000_000,
                })
                .stop(|_| {}),
            Work::new("Setting up Build box")
                .progress(Progress::Step {
                    label: "Uploading the backend".into(),
                    index: 1,
                    total: 4,
                })
                .stop(|_| {})
                .retry(|_| {}),
            Work::new("Deleting fix/login-redirect"),
        ]
        .map(|work| background::start(work, cx))
    });
    capture.open(gpui::WindowAppearance::Dark, |_, _| Shown);
    capture.settle("running work");
    capture.save_png(&out.join("running.png"));
    let [removal, download, setup, deletion] = works;
    capture.app().update(|cx| {
        background::progress(removal, Progress::Counted { done: 5, total: 19 }, cx);
        background::advance(
            removal,
            "",
            Some(("feat/usage-filters".into(), "Uncommitted changes".into())),
            cx,
        );
        background::progress(
            removal,
            Progress::Counted {
                done: 18,
                total: 19,
            },
            cx,
        );
        background::advance(
            removal,
            "",
            Some(("feat/role-editor".into(), "Session running".into())),
            cx,
        );
        background::finish(removal, "Removed 17 of 19 worktrees", cx);
        background::dismiss(download, cx);
        background::fail(setup, "Couldn’t set up Build box", "Permission denied", cx);
        background::finish(deletion, "Deleted fix/login-redirect", cx);
    });
    capture.settle("ended work");
    capture.save_png(&out.join("ended.png"));
}
