use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, RADIUS_DESKTOP, Theme};

use super::SettingsLook;
use crate::a11y::Named;
use crate::theme::theme;
use crate::type_scale::{PX_11, PX_12, PX_13, TextStep, TypeScaled};

const TABLE_HEAD_TRACKING: f32 = 0.08;

type RowPress = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

struct Press {
    id: SharedString,
    label: SharedString,
    hover: Hsla,
    on_click: RowPress,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListDensity {
    #[default]
    List,
    Table,
    CompactTable,
    Detail,
}

pub struct SettingsListRow {
    density: ListDensity,
    press: Option<Press>,
    children: Vec<AnyElement>,
}

impl SettingsListRow {
    pub fn new() -> Self {
        Self {
            density: ListDensity::List,
            press: None,
            children: Vec::new(),
        }
    }

    pub fn density(mut self, density: ListDensity) -> Self {
        self.density = density;
        self
    }

    pub fn on_click(
        mut self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        hover: Hsla,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.press = Some(Press {
            id: id.into(),
            label: label.into(),
            hover,
            on_click: Rc::new(on_click),
        });
        self
    }

    pub fn into_element(self, divided: bool, look: SettingsLook) -> AnyElement {
        let row = div()
            .flex()
            .items_center()
            .px(px(16.))
            .map(|row| match self.density {
                ListDensity::List => row.gap(px(12.)).py(px(10.)),
                ListDensity::Table => row.min_h(px(44.)).py(px(6.)),
                ListDensity::CompactTable => row.min_h(px(28.)).py(px(4.)),
                ListDensity::Detail => row.items_start().py(px(12.)),
            })
            .when(divided, |row| row.border_t_1().border_color(look.separator))
            .children(self.children);
        match self.press {
            Some(press) => {
                let on_click = press.on_click;
                let selector = press.id.clone();
                row.id(press.id)
                    .debug_selector(move || selector.to_string())
                    .named(gpui::Role::Button, press.label)
                    .cursor_pointer()
                    .hover(move |style| style.bg(press.hover))
                    .on_click(move |event, window, cx| on_click(event, window, cx))
                    .into_any_element()
            }
            None => row.into_any_element(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TableHeadLook {
    pub fill: Option<Hsla>,
    pub ink: Hsla,
    pub text_size: TextStep,
    pub tracking_em: f32,
    pub uppercase: bool,
    pub align_last_right: bool,
}

impl TableHeadLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            fill: Some(theme.fill_subtle),
            ink: theme.text_faint,
            text_size: PX_11,
            tracking_em: TABLE_HEAD_TRACKING,
            uppercase: true,
            align_last_right: false,
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            fill: None,
            ink: tokens.ink3,
            text_size: PX_12,
            tracking_em: 0.,
            uppercase: false,
            align_last_right: false,
        }
    }
}

pub fn table_head<'a>(
    columns: impl IntoIterator<Item = (&'a str, Option<Pixels>)>,
    theme: &Theme,
) -> AnyElement {
    table_head_look(columns, TableHeadLook::minicode(theme))
}

pub fn table_head_look<'a>(
    columns: impl IntoIterator<Item = (&'a str, Option<Pixels>)>,
    look: TableHeadLook,
) -> AnyElement {
    let mut columns = columns.into_iter().peekable();
    div()
        .flex()
        .px(px(16.))
        .py(px(8.))
        .whitespace_nowrap()
        .when_some(look.fill, |head, fill| {
            head.rounded_t(RADIUS_DESKTOP.lg - px(1.)).bg(fill)
        })
        .text_step(look.text_size)
        .font_weight(FontWeight::SEMIBOLD)
        .letter_spacing(look.text_size.tracking(look.tracking_em))
        .text_color(look.ink)
        .children(std::iter::from_fn(|| {
            let (label, width) = columns.next()?;
            let cell = div()
                .when(look.align_last_right && columns.peek().is_none(), |cell| {
                    cell.text_right()
                })
                .child(if look.uppercase {
                    label.to_uppercase()
                } else {
                    label.to_owned()
                });
            Some(match width {
                Some(width) => cell.w(width).flex_none(),
                None => cell.flex_1().min_w_0(),
            })
        }))
        .into_any_element()
}

impl Default for SettingsListRow {
    fn default() -> Self {
        Self::new()
    }
}

impl ParentElement for SettingsListRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

const FACT_PADDING_Y: Pixels = px(11.);

#[derive(IntoElement)]
pub struct Facts {
    rows: Vec<(SharedString, AnyElement)>,
}

impl Facts {
    pub fn new() -> Self {
        Self { rows: Vec::new() }
    }

    pub fn row(mut self, label: impl Into<SharedString>, value: Option<impl IntoElement>) -> Self {
        if let Some(value) = value {
            self.rows.push((label.into(), value.into_any_element()));
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl Default for Facts {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for Facts {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *theme(cx);
        let rows = self
            .rows
            .into_iter()
            .enumerate()
            .map(|(index, (label, value))| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .px(px(16.))
                    .py(FACT_PADDING_Y)
                    .when(index > 0, |row| {
                        row.border_t_1().border_color(theme.stroke_separator)
                    })
                    .child(div().flex_none().child(label))
                    .child(div().min_w_0().flex().justify_end().truncate().child(value))
            })
            .collect::<Vec<_>>();
        div()
            .when(!rows.is_empty(), |table| {
                table
                    .overflow_hidden()
                    .rounded(RADIUS_DESKTOP.lg)
                    .border_1()
                    .border_color(theme.stroke_control)
                    .bg(theme.fill_subtle)
                    .text_step(PX_13)
                    .text_color(theme.text_tertiary)
            })
            .children(rows)
    }
}

pub fn section_label(label: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .mt(px(22.))
        .mb(px(8.))
        .text_step(PX_12)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme(cx).text_tertiary)
        .child(label.into())
}
