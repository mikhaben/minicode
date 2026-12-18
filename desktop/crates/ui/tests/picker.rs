use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Role, Styled, TestAppContext,
    Window, div, px,
};
use minicode_ui::menu::picker::{PickerOption, picker_option, picker_panel};

struct Picker;

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = minicode_ui::theme(cx);
        div().w(px(272.)).child(picker_panel().child(picker_option(
            "option", Role::ListBoxOption,
            PickerOption {
                icon: minicode_ui::HugeIcon::Lock.into(),
                icon_ink: theme.text,
                label: "Supervised".into(),
                label_ink: theme.text,
                detail: Some("Ask before running commands and editing files, including commands with long descriptions".into()),
                checked: true,
                state: minicode_ui::menu::picker::PickerRowState::KeyboardActive,
            }, theme,
        )))
    }
}

#[gpui::test]
fn detail_starts_at_the_title_end_and_both_marks_follow_the_title_not_the_wrapped_row(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ))
    });
    let (_, cx) = cx.add_window_view(|_, _| Picker);
    cx.run_until_parked();
    let title = cx.debug_bounds("option-title").expect("title");
    let detail = cx.debug_bounds("option-detail").expect("detail");
    let icon = cx.debug_bounds("option-icon").expect("icon");
    let check = cx.debug_bounds("option-check").expect("check");
    assert_eq!(title.size.height, px(18.), "title line height");
    assert_eq!(detail.top(), title.bottom(), "no gap above detail");
    assert!(detail.size.height > px(16.), "the hint wraps");
    assert!(
        (icon.center().y - title.center().y).abs() <= px(0.5),
        "icon follows title"
    );
    assert!(
        (check.center().y - title.center().y).abs() <= px(0.5),
        "check follows title"
    );
}

struct SearchPicker(gpui::Entity<minicode_ui::Field>);

impl Render for SearchPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use minicode_ui::menu::picker::{picker_footer, picker_line, picker_search};
        let theme = minicode_ui::theme(cx);
        let line = |id, label, checked| {
            picker_line(
                id,
                Role::ListBoxOption,
                minicode_ui::Icon::new(
                    minicode_ui::HugeIcon::GitBranch,
                    px(16.),
                    theme.text_tertiary,
                ),
                label,
                checked,
                minicode_ui::menu::picker::PickerRowState::Idle,
                theme,
            )
        };
        div()
            .w(px(272.))
            .flex()
            .flex_col()
            .child(picker_search(self.0.clone(), theme))
            .child(
                picker_panel()
                    .debug_selector(|| "choices".to_owned())
                    .child(line("first", "main", true))
                    .child(line("second", "feature", false)),
            )
            .child(picker_footer(line("footer", "New branch", false), theme))
    }
}

#[gpui::test]
fn one_line_choices_search_and_footer_share_the_panel_metrics(cx: &mut TestAppContext) {
    use gpui::AppContext;
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (_, cx) = cx.add_window_view(|_, cx| {
        SearchPicker(cx.new(|cx| minicode_ui::Field::new(minicode_ui::FieldKind::SingleLine, cx)))
    });
    cx.run_until_parked();
    let choices = cx.debug_bounds("choices").expect("panel");
    let first = cx.debug_bounds("first-title").expect("title");
    let second = cx.debug_bounds("second-title").expect("second title");
    let icon = cx.debug_bounds("first-icon").expect("icon");
    let check = cx.debug_bounds("first-check").expect("check");
    assert_eq!(first.size.height, px(18.));
    assert_eq!(icon.left() - choices.left(), px(12.));
    assert_eq!(first.left() - icon.right(), px(10.));
    assert_eq!(check.left() - first.right(), px(10.));
    assert_eq!(choices.right() - check.right(), px(12.));
    assert_eq!(
        second.top() - first.bottom(),
        px(14.),
        "two 6-point row pads plus a 2-point gap"
    );
    let search = cx.debug_bounds("picker-search").expect("search");
    let divider = cx.debug_bounds("picker-search-divider").expect("divider");
    let search_icon = cx.debug_bounds("picker-search-icon").expect("search icon");
    let field = cx.debug_bounds("picker-search-field").expect("field");
    assert_eq!(field.left() - search_icon.right(), px(10.));
    assert_eq!(divider.left(), search.left());
    assert_eq!(divider.right(), search.right());
    assert_eq!(divider.size.height, px(1.));
    let footer = cx.debug_bounds("picker-footer").expect("footer");
    let footer_icon = cx.debug_bounds("footer-icon").expect("footer icon");
    let footer_check = cx.debug_bounds("footer-check").expect("footer check slot");
    assert_eq!(footer_icon.left() - footer.left(), px(12.));
    assert_eq!(footer.right() - footer_check.right(), px(12.));
    assert_eq!(footer_icon.top() - footer.top(), px(12.));
}

struct LongPicker {
    active: usize,
    rendered: std::rc::Rc<std::cell::Cell<usize>>,
}

impl Render for LongPicker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rendered = self.rendered.clone();
        div().h(px(160.)).w(px(272.)).flex().flex_col().child(
            minicode_ui::menu::picker::PickerList::new(
                "large-picker",
                (0..10_000).map(|index| index.to_string().into()).collect(),
                Some(self.active),
                px(30.),
                move |index, _, _| {
                    rendered.set(rendered.get() + 1);
                    div()
                        .debug_selector(move || format!("large-row-{index}"))
                        .h(px(30.))
                        .child(index.to_string())
                        .into_any_element()
                },
            ),
        )
    }
}

#[gpui::test]
fn a_large_picker_only_builds_visible_rows_and_reveals_the_keyboard_active_row(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ))
    });
    let rendered = std::rc::Rc::new(std::cell::Cell::new(0));
    let (picker, cx) = cx.add_window_view(|_, _| LongPicker {
        active: 0,
        rendered: rendered.clone(),
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("large-row-0").is_some());
    assert!(
        cx.debug_bounds("large-row-9999").is_none(),
        "off-screen rows are not built"
    );
    assert!(
        rendered.get() < 10_000,
        "opening the list does not build every row"
    );
    picker.update(cx, |picker, cx| {
        picker.active = 9999;
        cx.notify();
    });
    cx.run_until_parked();
    let last = cx
        .debug_bounds("large-row-9999")
        .expect("active final row revealed");
    let list = cx.debug_bounds("large-picker").expect("list body");
    assert!(last.top() >= list.top() && last.bottom() <= list.bottom());
    assert!(cx.debug_bounds("large-row-0").is_none());
}

struct CountedSearch(gpui::Entity<minicode_ui::Field>, usize);

impl Render for CountedSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use minicode_ui::menu::picker::picker_search_over;
        let theme = *minicode_ui::theme(cx);
        div()
            .w(px(272.))
            .child(picker_search_over(self.1, self.0.clone(), &theme, cx))
    }
}

#[gpui::test]
fn a_picker_shows_its_search_only_above_fifteen_items(cx: &mut TestAppContext) {
    use gpui::AppContext;
    use minicode_ui::menu::picker::SEARCH_ABOVE;
    assert_eq!(SEARCH_ABOVE, 15);
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    for (items, shown) in [(SEARCH_ABOVE, false), (SEARCH_ABOVE + 1, true)] {
        let (_, cx) = cx.add_window_view(|_, cx| {
            CountedSearch(
                cx.new(|cx| minicode_ui::Field::new(minicode_ui::FieldKind::SingleLine, cx)),
                items,
            )
        });
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("picker-search").is_some(),
            shown,
            "{items} items"
        );
    }
}
