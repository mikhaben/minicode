use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use super::SettingsLook;
use crate::a11y::Named;
use crate::button::{IconButton, IconButtonSize};
use crate::icon::HugeIcon;
use crate::text::tabular_nums;
use crate::type_scale::{PX_12, TypeScaled};

type PageHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub fn page_count(total: usize, per_page: usize) -> usize {
    total.div_ceil(per_page.max(1)).max(1)
}

pub fn page_rows(page: usize, per_page: usize, total: usize) -> Range<usize> {
    let page = page.min(page_count(total, per_page) - 1);
    let start = (page * per_page).min(total);
    start..(start + per_page).min(total)
}

#[derive(IntoElement)]
pub struct Pagination {
    id: SharedString,
    page: usize,
    per_page: usize,
    total: usize,
    look: SettingsLook,
    on_page: Option<PageHandler>,
}

impl Pagination {
    pub fn new(
        id: impl Into<SharedString>,
        page: usize,
        per_page: usize,
        total: usize,
        look: SettingsLook,
    ) -> Self {
        Self {
            id: id.into(),
            page,
            per_page,
            total,
            look,
            on_page: None,
        }
    }

    pub fn on_page(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_page = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Pagination {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let pages = page_count(self.total, self.per_page);
        if pages <= 1 {
            return div().into_any_element();
        }
        let page = self.page.min(pages - 1);
        let rows = page_rows(page, self.per_page, self.total);
        let look = self.look;
        let step = |id: &str, glyph, label: &'static str, target: Option<usize>| {
            let handler = self.on_page.clone();
            IconButton::new(
                SharedString::from(format!("{}-{id}", self.id)),
                glyph,
                px(14.),
                label,
            )
            .size(IconButtonSize::Regular)
            .disabled(target.is_none())
            .on_click(move |_, window, cx| {
                if let (Some(handler), Some(target)) = (&handler, target) {
                    handler(target, window, cx)
                }
            })
        };
        let range = format!("{}–{} of {}", rows.start + 1, rows.end, self.total);
        let selector = self.id.clone();
        div()
            .id(self.id.clone())
            .debug_selector(move || selector.to_string())
            .role(Role::Navigation)
            .flex()
            .items_center()
            .gap(px(4.))
            .px(look.row_padding_x)
            .py(px(8.))
            .border_t_1()
            .border_color(look.separator)
            .child(
                div()
                    .id(SharedString::from(format!("{}-range", self.id)))
                    .flex_1()
                    .min_w_0()
                    .text_step(PX_12)
                    .text_color(look.muted)
                    .font_features(tabular_nums())
                    .named(Role::Status, range.clone())
                    .child(range),
            )
            .child(step(
                "previous",
                HugeIcon::ChevronLeft,
                "Previous page",
                page.checked_sub(1),
            ))
            .child(step(
                "next",
                HugeIcon::ChevronRight,
                "Next page",
                (page + 1 < pages).then_some(page + 1),
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_hold_whole_rows_and_clamp_to_the_last_page() {
        assert_eq!(page_count(0, 25), 1);
        assert_eq!(page_count(25, 25), 1);
        assert_eq!(page_count(26, 25), 2);
        assert_eq!(page_rows(0, 25, 60), 0..25);
        assert_eq!(page_rows(2, 25, 60), 50..60);
        assert_eq!(page_rows(9, 25, 60), 50..60);
        assert_eq!(page_rows(0, 25, 0), 0..0);
    }
}
