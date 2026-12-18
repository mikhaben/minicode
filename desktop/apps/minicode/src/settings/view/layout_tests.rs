use super::SettingsView;
use gpui::{AppContext, Context, IntoElement, ParentElement, Render, TestAppContext, Window};
use minicode_ui::controls::{SettingsGroup, SettingsLook, SettingsPage, SettingsRow};
use minicode_ui::measure_probe::MeasureCount;

const ROWS: usize = 24;
const MEASURES_PER_ROW: u32 = 10;

struct ProbePage(MeasureCount);

impl Render for ProbePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = SettingsLook::minicode(minicode_ui::theme(cx));
        SettingsPage::new("Probe", look).child(SettingsGroup::new(look).rows((0..ROWS).map(
            |index| {
                SettingsRow::new(format!("Setting {index}"))
                    .description("A description long enough to wrap at a narrow width.")
                    .control(self.0.probe())
            },
        )))
    }
}

fn settings_with_probe_page(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<SettingsView>,
    MeasureCount,
    &mut gpui::VisualTestContext,
    tempfile::TempDir,
) {
    let root = tempfile::tempdir().expect("isolated settings layout");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let runtime = cx.read(|cx| {
        cx.global::<crate::settings::runtime::SettingsRuntime>()
            .clone()
    });
    let count = MeasureCount::default();
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsView::new(Vec::new(), runtime.store, runtime.shortcuts, cx)
    });
    let page = cx.new(|_| ProbePage(count.clone()));
    view.update(cx, |view, cx| {
        view.panel = Some(page.into());
        cx.notify();
    });
    cx.run_until_parked();
    count.take();
    (view, count, cx, root)
}

fn assert_bounded(measures: u32, frame: &str) {
    assert!(
        measures > 0 && measures <= ROWS as u32 * MEASURES_PER_ROW,
        "{frame} measured {ROWS} rows {measures} times, more than {MEASURES_PER_ROW} each"
    );
}

#[gpui::test]
fn a_settings_frame_lays_each_row_out_a_bounded_number_of_times(cx: &mut TestAppContext) {
    let (_view, count, cx, _root) = settings_with_probe_page(cx);
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    assert_bounded(count.take(), "one Settings frame");
}

#[gpui::test]
fn a_trackpad_scroll_step_lays_each_row_out_a_bounded_number_of_times(cx: &mut TestAppContext) {
    let (view, count, cx, _root) = settings_with_probe_page(cx);
    let area = view.read_with(cx, |view, _| view.scroll.bounds());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: area.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-40.))),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    let scrolled = view.read_with(cx, |view, _| view.scroll.offset().y);
    assert!(
        scrolled < gpui::px(0.),
        "the probe page did not scroll; it must be taller than the window"
    );
    assert_bounded(count.take(), "one Settings scroll step");
}
