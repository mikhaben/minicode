use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div,
    px,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::controls::{SettingsGroup, SettingsLook, SettingsPage, SettingsRow};
use minicode_ui::measure_probe::MeasureCount;

const ROWS: usize = 24;
const COLUMNS_ABOVE: usize = 3;
const MEASURES_PER_ROW: u32 = 10;

struct NestedPage(MeasureCount);

impl Render for NestedPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let look = SettingsLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        let rows = (0..ROWS).map(|index| {
            SettingsRow::new(format!("Setting {index}"))
                .description("A description long enough to wrap at a narrow width.")
                .control(self.0.probe())
        });
        let mut page: AnyElement = SettingsPage::new("Page", look)
            .child(SettingsGroup::new(look).title("Group").rows(rows))
            .into_any_element();
        for _ in 0..COLUMNS_ABOVE {
            page = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(page)
                .into_any_element();
        }
        div().size_full().child(page)
    }
}

#[gpui::test]
fn nested_flex_columns_do_not_multiply_how_often_a_settings_row_is_laid_out(
    cx: &mut TestAppContext,
) {
    let count = MeasureCount::default();
    let probe = count.clone();
    let (_, cx) = cx.add_window_view(|_, _| NestedPage(probe));
    cx.run_until_parked();
    count.take();
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    let measures = count.take();
    assert!(
        measures > 0 && measures <= ROWS as u32 * MEASURES_PER_ROW,
        "{ROWS} rows under {COLUMNS_ABOVE} flex columns were measured {measures} times in one frame"
    );
}
