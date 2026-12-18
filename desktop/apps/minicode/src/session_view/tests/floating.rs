use super::*;
use crate::session_view::FLOATING_ROW;
use crate::session_view::feed::FEED;
use minicode_app_client::rules::BADGE_NAMESPACE;
use minicode_connection::minicode_protocol::sessions::{AttrValue, Attributes};

fn bounds(cx: &mut gpui::VisualTestContext, selector: &'static str) -> gpui::Bounds<gpui::Pixels> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn badge(opened: &mut Opened) {
    opened.view.update(opened.cx, |view, cx| {
        let mut host = view.live().value().cloned().expect("a loaded session");
        host.attributes = Attributes::from([(
            BADGE_NAMESPACE.to_owned(),
            std::collections::BTreeMap::from([(
                "role".to_owned(),
                AttrValue::Text("captain".to_owned()),
            )]),
        )]);
        view.seed(host, cx);
    });
    opened.cx.run_until_parked();
}

fn attach(opened: &mut Opened) {
    let names: Vec<String> = vec!["notes.txt".into(), "plan.txt".into()];
    opened.view.update(opened.cx, |view, cx| {
        view.composer.update(cx, |composer, cx| {
            let files = names
                .iter()
                .map(|name| {
                    minicode_ui::draft_files::DraftFile::new(
                        minicode_ui::draft_files::Bytes::Held(std::sync::Arc::new(vec![0; 4])),
                        name,
                        Some("text/plain"),
                        4,
                    )
                })
                .collect();
            composer.add(files, cx);
        })
    });
    opened.cx.run_until_parked();
}

#[gpui::test]
fn attached_cards_stay_inside_the_composer_while_the_badge_floats(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(long_conversation(), cx);
    });
    badge(&mut opened);
    attach(&mut opened);
    let composer = bounds(opened.cx, "composer");
    let cards = bounds(opened.cx, "composer-cards");
    assert!(
        composer.contains(&cards.origin) && cards.bottom() <= composer.bottom(),
        "the cards sit inside the composer: {cards:?} in {composer:?}"
    );
    let row = bounds(opened.cx, FLOATING_ROW);
    let pill = bounds(opened.cx, "composer-badge-role");
    assert!(
        row.contains(&pill.center()) && row.bottom() <= composer.top(),
        "the badge floats above the composer: {pill:?} in {row:?}"
    );
    let last = bounds(opened.cx, "reply-a2");
    assert!(
        last.bottom() <= row.top(),
        "at the feed's end its last line reads above the row: {last:?} {row:?}"
    );
}

#[gpui::test]
fn a_badge_floats_over_the_feed_without_moving_the_composer_or_hiding_the_last_line(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(long_conversation(), cx);
    });
    let composer = bounds(opened.cx, "composer");
    let feed = bounds(opened.cx, FEED);
    assert!(opened.cx.debug_bounds(FLOATING_ROW).is_none());
    badge(&mut opened);
    let row = bounds(opened.cx, FLOATING_ROW);
    assert_eq!(
        bounds(opened.cx, "composer"),
        composer,
        "the composer stays put"
    );
    assert_eq!(bounds(opened.cx, FEED), feed, "the feed keeps its height");
    assert!(
        row.bottom() <= composer.top() && row.top() >= feed.top(),
        "the row floats over the feed's bottom: {row:?} above {composer:?}"
    );
    let pill = bounds(opened.cx, "composer-badge-role");
    assert!(
        row.contains(&pill.center()),
        "the badge is in the floating row"
    );
    let last = bounds(opened.cx, "reply-a2");
    assert!(
        last.bottom() <= row.top(),
        "at the feed's end its last line reads above the row: {last:?} {row:?}"
    );
}

struct FloatingPage(Entity<SessionView>);

impl Render for FloatingPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(minicode_ui::theme(cx).bg)
            .flex()
            .child(self.0.clone())
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen floating badge and in-composer cards over a conversation; set FLOATING_CAPTURE_OUT"]
fn capture_floating_badge_and_composer_cards() {
    let out = std::path::PathBuf::from(
        std::env::var("FLOATING_CAPTURE_OUT").expect("FLOATING_CAPTURE_OUT"),
    );
    std::fs::create_dir_all(&out).expect("capture directory");
    let data = tempfile::tempdir().expect("isolated preferences");
    let runtime = minicode_connection::runtime().expect("runtime");
    let handle = runtime.handle().clone();
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let opened = Rc::new(std::cell::RefCell::new(None));
    let staged = opened.clone();
    capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(handle, crate::app::client_options())
        });
        let machine = Machine {
            machines,
            id: minicode_connection::machines::MachineId("atlas".into()),
        };
        let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
        let key = DraftKey {
            environment_id: "atlas".into(),
            session_id: "s-1".into(),
        };
        let clock = Rc::new(Clock::system());
        let view = cx.new(|cx| SessionView::new(key, "row-1".into(), composer, machine, clock, cx));
        *staged.borrow_mut() = Some(view.clone());
        FloatingPage(view)
    });
    let view: Entity<SessionView> = opened.borrow().clone().expect("the session view");
    view.update(capture.app(), |view, cx| {
        view.step(long_conversation(), cx);
        let mut host = view.live().value().cloned().expect("a loaded session");
        host.attributes = Attributes::from([(
            BADGE_NAMESPACE.to_owned(),
            std::collections::BTreeMap::from([(
                "role".to_owned(),
                AttrValue::Text("captain".to_owned()),
            )]),
        )]);
        view.seed(host, cx);
        view.composer.update(cx, |composer, cx| {
            let file = |name: &str| {
                minicode_ui::draft_files::DraftFile::new(
                    minicode_ui::draft_files::Bytes::Held(std::sync::Arc::new(vec![0; 4])),
                    name,
                    Some("text/plain"),
                    4,
                )
            };
            composer.add(vec![file("notes.txt"), file("plan.txt")], cx);
        });
    });
    capture.settle("floating badge and composer cards");
    capture.save_png(&out.join("floating-badge-composer-cards.png"));
}
