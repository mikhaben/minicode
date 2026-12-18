use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, Modifiers, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, point, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::controls::{Pagination, SettingsGroup, SettingsLook};
use minicode_ui::{Field, FieldColors, FieldKind, InputLook, TextInput};

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
}

struct Host {
    field: Entity<Field>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        div().p(px(40.)).child(
            TextInput::new("probe", self.field.clone(), InputLook::minicode(&theme))
                .width(px(208.)),
        )
    }
}

fn input(cx: &mut TestAppContext) -> (Entity<Field>, &mut VisualTestContext) {
    setup(cx);
    let field = cx.new(|cx| {
        let mut field = Field::new(FieldKind::SingleLine, cx);
        field.set_text("https://gitlab.com", cx);
        field
    });
    let shown = field.clone();
    let (_, cx) = cx.add_window_view(move |window, _| {
        window.activate_window();
        Host { field: shown }
    });
    cx.run_until_parked();
    (field, cx)
}

#[gpui::test]
fn a_single_line_input_is_a_button_high_and_centres_its_text(cx: &mut TestAppContext) {
    let (field, cx) = input(cx);
    let frame = cx.debug_bounds("probe").expect("the input frame");
    assert_eq!(
        frame.size.height,
        px(28.),
        "a settings input matches a 28 pt Button"
    );
    assert_eq!(frame.size.width, px(208.));
    let text = field
        .read_with(cx, |field, _| field.text_bounds())
        .expect("the field laid out its text");
    let offset = (text.center().y - frame.center().y).abs();
    assert!(
        offset < px(1.),
        "text centre {:?} sits {offset:?} off the frame centre {:?}",
        text.center(),
        frame.center()
    );
}

#[gpui::test]
fn a_press_in_the_frame_padding_focuses_the_field(cx: &mut TestAppContext) {
    let (field, cx) = input(cx);
    let frame = cx.debug_bounds("probe").expect("the input frame");
    cx.simulate_click(
        point(frame.origin.x + px(3.), frame.center().y),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(cx.update(|window, cx| field.focus_handle(cx).is_focused(window)));
}

struct Disclosed {
    open: bool,
    asked: Rc<RefCell<Vec<bool>>>,
}

impl Render for Disclosed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = SettingsLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        let entity = cx.entity();
        let asked = self.asked.clone();
        let mut group = SettingsGroup::new(look).disclosure(
            "advanced",
            "Advanced",
            self.open,
            move |open, _, cx| {
                asked.borrow_mut().push(open);
                entity.update(cx, |host, cx| {
                    host.open = open;
                    cx.notify();
                });
            },
        );
        if self.open {
            group = group.row(minicode_ui::controls::SettingsRow::new("Hidden setting"));
        }
        div().w(px(600.)).child(group)
    }
}

#[gpui::test]
fn a_disclosure_row_asks_for_the_other_state_and_reveals_its_rows(cx: &mut TestAppContext) {
    setup(cx);
    let asked = Rc::new(RefCell::new(Vec::new()));
    let log = asked.clone();
    let (host, cx) = cx.add_window_view(move |_, _| Disclosed {
        open: false,
        asked: log,
    });
    cx.run_until_parked();
    for _ in 0..2 {
        let row = cx.debug_bounds("advanced").expect("the disclosure row");
        cx.simulate_click(row.center(), Modifiers::none());
        cx.run_until_parked();
    }
    assert_eq!(*asked.borrow(), [true, false]);
    assert!(!host.read_with(cx, |host, _| host.open));
}

struct Pager {
    page: usize,
    total: usize,
}

impl Render for Pager {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = SettingsLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        let entity = cx.entity();
        div().w(px(600.)).child(
            Pagination::new("pages", self.page, 25, self.total, look).on_page(
                move |page, _, cx| {
                    entity.update(cx, |host, cx| {
                        host.page = page;
                        cx.notify();
                    })
                },
            ),
        )
    }
}

#[gpui::test]
fn the_pager_steps_between_pages_and_stops_at_both_ends(cx: &mut TestAppContext) {
    use minicode_ui::locator::Target;

    setup(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (host, cx) = cx.add_window_view(|_, _| Pager { page: 0, total: 60 });
    cx.run_until_parked();
    let press = |cx: &mut VisualTestContext, id: &str, expected_target: Target| {
        let target = cx.update(|window, cx| {
            let frame = minicode_ui::locator::fresh_frame(window, cx);
            minicode_ui::locator::find(
                &frame,
                &minicode_ui::locator::Find::Id(id.into()),
                Some(expected_target),
            )
            .expect("a pager button")
            .clone()
        });
        cx.simulate_click(target.bounds.center(), Modifiers::none());
        cx.run_until_parked();
    };
    let page = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.page);
    press(cx, "pages-previous", Target::Surface);
    assert_eq!(page(cx), 0, "no page before the first");
    for (expected, target) in [(1, Target::Press), (2, Target::Press), (2, Target::Surface)] {
        press(cx, "pages-next", target);
        assert_eq!(page(cx), expected);
    }
    host.update(cx, |host, cx| {
        host.total = 25;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("pages").is_none(),
        "one page of rows draws no pager"
    );
}
