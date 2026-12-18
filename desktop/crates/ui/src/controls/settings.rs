use crate::focus::TracksButton;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, Outline,
    ParentElement, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder, px, relative,
};
use minicode_theme::{MiniTokens, RADIUS_DESKTOP, Theme};

use super::SettingsListRow;
use crate::a11y::Named;
use crate::icon::{Glyph, Icon};
use crate::reveal_light::RevealLit;
use crate::type_scale::{
    LEADING_RELAXED, PX_12, PX_13, PX_14, PX_15, PX_20, TextStep, TypeScaled, XS,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettingsLook {
    pub ink: Hsla,
    pub muted: Hsla,
    pub title_size: TextStep,
    pub title_line: Pixels,
    pub description_size: TextStep,
    pub description_max_width: Pixels,
    pub header_gap: Pixels,
    pub group_gap: Pixels,
    pub caption_ink: Hsla,
    pub caption_size: TextStep,
    pub caption_weight: FontWeight,
    pub caption_padding_x: Pixels,
    pub caption_gap: Pixels,
    pub card_radius: Pixels,
    pub card_fill: Hsla,
    pub card_border: Hsla,
    pub row_padding_x: Pixels,
    pub row_padding_y: Pixels,
    pub row_min_height: Option<Pixels>,
    pub row_gap: Pixels,
    pub row_centered: bool,
    pub separator: Hsla,
    pub separator_inset: Pixels,
    pub row_hover_fill: Hsla,
    pub label_size: TextStep,
    pub label_weight: FontWeight,
    pub code_ink: Hsla,
    pub row_description_size: TextStep,
    pub row_description_gap: Pixels,
    pub control_max: Option<f32>,
    pub nav_group_gap: Pixels,
    pub nav_group_rule: Option<Hsla>,
    pub nav_row_gap: Pixels,
    pub nav_heading_ink: Hsla,
    pub nav_heading_size: TextStep,
    pub nav_icon_opacity: f32,
    pub nav_height: Option<Pixels>,
    pub nav_padding_x: Pixels,
    pub nav_padding_y: Pixels,
    pub nav_gap: Pixels,
    pub nav_radius: Pixels,
    pub nav_text_size: TextStep,
    pub nav_weight: FontWeight,
    pub nav_icon: Pixels,
    pub nav_ink: Hsla,
    pub nav_hover_fill: Hsla,
    pub nav_hover_ink: Hsla,
    pub nav_active_fill: Hsla,
    pub nav_fill_inset: Pixels,
    pub nav_active_ink: Hsla,
    pub nav_focus: Outline,
}

impl SettingsLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            ink: theme.text,
            muted: theme.text_tertiary,
            title_size: PX_20,
            title_line: px(25.),
            description_size: PX_13.with_leading(LEADING_RELAXED),
            description_max_width: px(576.),
            header_gap: px(16.),
            group_gap: px(32.),
            caption_ink: theme.text,
            caption_size: PX_13,
            caption_weight: FontWeight::SEMIBOLD,
            caption_padding_x: px(0.),
            caption_gap: px(10.),
            card_radius: RADIUS_DESKTOP.lg,
            card_fill: theme.fill_subtle,
            card_border: theme.stroke_control,
            row_padding_x: px(16.),
            row_padding_y: px(14.),
            row_min_height: None,
            row_gap: px(24.),
            row_centered: false,
            separator: theme.stroke_separator,
            separator_inset: px(0.),
            row_hover_fill: theme.fill_hover,
            label_size: PX_13,
            label_weight: FontWeight::MEDIUM,
            code_ink: theme.text_secondary,
            row_description_size: PX_12.with_leading(LEADING_RELAXED),
            row_description_gap: px(4.),
            control_max: Some(0.6),
            nav_group_gap: px(20.),
            nav_group_rule: None,
            nav_row_gap: px(1.),
            nav_heading_ink: theme.text_faint,
            nav_heading_size: XS,
            nav_icon_opacity: 0.7,
            nav_height: None,
            nav_padding_x: px(8.),
            nav_padding_y: px(6.),
            nav_gap: px(8.),
            nav_radius: RADIUS_DESKTOP.sm,
            nav_text_size: PX_14,
            nav_weight: FontWeight::MEDIUM,
            nav_icon: px(16.),
            nav_ink: theme.text_tertiary,
            nav_hover_fill: theme.fill_subtle,
            nav_hover_ink: theme.text,
            nav_active_fill: theme.fill_selected,
            nav_fill_inset: crate::row_fill::ROW_FILL_INSET,
            nav_active_ink: theme.text,
            nav_focus: crate::focus::minicode_outline(theme),
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            ink: tokens.ink,
            muted: tokens.ink3,
            title_size: PX_20,
            title_line: px(25.),
            description_size: PX_13,
            description_max_width: px(576.),
            header_gap: px(16.),
            group_gap: px(24.),
            caption_ink: tokens.ink3,
            caption_size: PX_13,
            caption_weight: FontWeight::SEMIBOLD,
            caption_padding_x: px(8.),
            caption_gap: px(8.),
            card_radius: tokens.r_lg,
            card_fill: tokens.surface,
            card_border: tokens.line,
            row_padding_x: px(16.),
            row_padding_y: px(8.),
            row_min_height: Some(px(66.)),
            row_gap: px(16.),
            row_centered: true,
            separator: tokens.line,
            separator_inset: px(16.),
            row_hover_fill: tokens.sunk,
            label_size: PX_15,
            label_weight: FontWeight(560.),
            code_ink: tokens.ink2,
            row_description_size: PX_13,
            row_description_gap: px(2.),
            control_max: None,
            nav_group_gap: px(16.),
            nav_group_rule: Some(tokens.line),
            nav_row_gap: px(2.),
            nav_heading_ink: tokens.ink3,
            nav_heading_size: PX_12,
            nav_icon_opacity: 1.,
            nav_height: Some(px(46.)),
            nav_padding_x: px(16.),
            nav_padding_y: px(0.),
            nav_gap: px(12.),
            nav_radius: tokens.r_sm,
            nav_text_size: PX_14,
            nav_weight: FontWeight(560.),
            nav_icon: px(19.),
            nav_ink: tokens.ink2,
            nav_hover_fill: tokens.sunk,
            nav_hover_ink: tokens.ink,
            nav_active_fill: tokens.sunk2,
            nav_fill_inset: px(0.),
            nav_active_ink: tokens.ink,
            nav_focus: crate::focus::minibot_outline(tokens),
        }
    }
}

#[derive(IntoElement)]
pub struct SettingsPage {
    title: SharedString,
    description: Option<SharedString>,
    look: SettingsLook,
    groups: Vec<AnyElement>,
}

impl SettingsPage {
    pub fn new(title: impl Into<SharedString>, look: SettingsLook) -> Self {
        Self {
            title: title.into(),
            description: None,
            look,
            groups: Vec::new(),
        }
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }
}

impl ParentElement for SettingsPage {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.groups.extend(elements);
    }
}

impl RenderOnce for SettingsPage {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let look = self.look;
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .pb(look.header_gap)
                    .child(
                        div()
                            .text_step(look.title_size)
                            .line_height(look.title_line)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(look.ink)
                            .child(self.title),
                    )
                    .when_some(self.description, |header, description| {
                        header.child(
                            div()
                                .mt(px(6.))
                                .max_w(look.description_max_width)
                                .text_step(look.description_size)
                                .text_color(look.muted)
                                .child(description),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(look.group_gap)
                    .children(full_width(self.groups)),
            )
    }
}

#[derive(IntoElement)]
pub struct SettingsGroup {
    title: Option<SharedString>,
    title_mark: Option<AnyElement>,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    look: SettingsLook,
    rows: Vec<GroupRow>,
}

type DisclosureHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

struct Disclosure {
    id: SharedString,
    label: SharedString,
    open: bool,
    on_toggle: DisclosureHandler,
}

enum GroupRow {
    Disclosure(Disclosure),
    Setting(SettingsRow),
    List(SettingsListRow),
    Empty(SharedString),
    Free(AnyElement),
}

impl SettingsGroup {
    pub fn new(look: SettingsLook) -> Self {
        Self {
            title: None,
            title_mark: None,
            description: None,
            action: None,
            look,
            rows: Vec::new(),
        }
    }

    pub fn title_mark(mut self, mark: impl IntoElement) -> Self {
        self.title_mark = Some(mark.into_any_element());
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    pub fn row(mut self, row: SettingsRow) -> Self {
        self.rows.push(GroupRow::Setting(row));
        self
    }

    pub fn list_row(mut self, row: SettingsListRow) -> Self {
        self.rows.push(GroupRow::List(row));
        self
    }

    pub fn disclosure(
        mut self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        open: bool,
        on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.rows.push(GroupRow::Disclosure(Disclosure {
            id: id.into(),
            label: label.into(),
            open,
            on_toggle: Rc::new(on_toggle),
        }));
        self
    }

    pub fn empty(mut self, text: impl Into<SharedString>) -> Self {
        self.rows.push(GroupRow::Empty(text.into()));
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = SettingsRow>) -> Self {
        for row in rows {
            self = self.row(row);
        }
        self
    }
}

impl ParentElement for SettingsGroup {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.rows.extend(elements.into_iter().map(GroupRow::Free));
    }
}

impl RenderOnce for SettingsGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = self.look;
        let mut first = true;
        let rows = self
            .rows
            .into_iter()
            .map(|row| {
                let divided = !std::mem::replace(&mut first, false);
                match row {
                    GroupRow::Disclosure(row) => row.into_element(divided, look, window, cx),
                    GroupRow::Setting(row) => row.into_element(!divided, look, cx),
                    GroupRow::List(row) => row.into_element(divided, look),
                    GroupRow::Empty(text) => div()
                        .px(px(16.))
                        .py(px(14.))
                        .when(divided, |line| {
                            line.border_t_1().border_color(look.separator)
                        })
                        .text_step(PX_12)
                        .text_color(look.muted)
                        .child(text)
                        .into_any_element(),
                    GroupRow::Free(element) => element,
                }
            })
            .collect::<Vec<_>>();
        let caption = (self.title.is_some() || self.action.is_some()).then(|| {
            div()
                .w_full()
                .flex()
                .items_end()
                .gap(px(16.))
                .px(look.caption_padding_x)
                .pb(look.caption_gap)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .when_some(self.title, |caption, title| {
                            caption.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .text_step(look.caption_size)
                                    .font_weight(look.caption_weight)
                                    .text_color(look.caption_ink)
                                    .children(self.title_mark)
                                    .child(title),
                            )
                        })
                        .when_some(self.description, |caption, description| {
                            caption.child(
                                div()
                                    .mt(px(4.))
                                    .text_step(look.row_description_size)
                                    .text_color(look.muted)
                                    .child(description),
                            )
                        }),
                )
                .when_some(self.action, |caption, action| {
                    caption.child(div().flex_none().pb(px(2.)).child(action))
                })
        });
        div().w_full().flex().flex_col().children(caption).child(
            div()
                .w_full()
                .overflow_hidden()
                .rounded(look.card_radius)
                .border_1()
                .border_color(look.card_border)
                .bg(look.card_fill)
                .flex()
                .flex_col()
                .children(full_width(rows)),
        )
    }
}

fn full_width(children: Vec<AnyElement>) -> impl Iterator<Item = AnyElement> {
    children
        .into_iter()
        .map(|child| div().w_full().child(child).into_any_element())
}

impl Disclosure {
    fn into_element(
        self,
        divided: bool,
        look: SettingsLook,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let focus = crate::focus::tab_stop(self.id.clone(), window, cx);
        let ring = look.nav_focus;
        let probe = crate::locator::locator(
            cx,
            crate::locator::Target::Press,
            Some(self.id.clone()),
            self.label.clone(),
        );
        let open = self.open;
        let toggle = self.on_toggle;
        let selector = self.id.clone();
        let hover = look.row_hover_fill;
        div()
            .id(self.id)
            .debug_selector(move || selector.to_string())
            .named(Role::Button, self.label.clone())
            .aria_expanded(open)
            .track_button(&focus)
            .focus_visible(move |style| style.outline(ring.width, ring.offset, ring.color))
            .relative()
            .children(probe)
            .flex()
            .items_center()
            .gap(look.row_gap)
            .px(look.row_padding_x)
            .py(look.row_padding_y)
            .when_some(look.row_min_height, |row, height| row.min_h(height))
            .when(divided, |row| row.border_t_1().border_color(look.separator))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_step(look.label_size)
                    .font_weight(look.label_weight)
                    .text_color(look.ink)
                    .child(self.label),
            )
            .child(Icon::new(
                if open {
                    crate::icon::HugeIcon::ChevronDown
                } else {
                    crate::icon::HugeIcon::ChevronRight
                },
                px(14.),
                look.muted,
            ))
            .on_click(move |_, window, cx| toggle(!open, window, cx))
            .into_any_element()
    }
}

pub struct SettingsRow {
    title: SharedString,
    description: Option<SharedString>,
    lead: Option<AnyElement>,
    icon: Option<Glyph>,
    code: bool,
    below: Option<AnyElement>,
    controls: Vec<AnyElement>,
    revealed: Option<RevealLit>,
}

impl SettingsRow {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            lead: None,
            icon: None,
            code: false,
            below: None,
            controls: Vec::new(),
            revealed: None,
        }
    }

    pub fn revealed(mut self, lit: Option<RevealLit>) -> Self {
        self.revealed = lit;
        self
    }

    pub fn icon(mut self, glyph: impl Into<Glyph>) -> Self {
        self.icon = Some(glyph.into());
        self
    }

    pub fn code(mut self) -> Self {
        self.code = true;
        self
    }

    pub fn below(mut self, below: impl IntoElement) -> Self {
        self.below = Some(below.into_any_element());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn lead(mut self, lead: impl IntoElement) -> Self {
        self.lead = Some(lead.into_any_element());
        self
    }

    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.controls.push(control.into_any_element());
        self
    }

    fn into_element(self, first: bool, look: SettingsLook, cx: &App) -> AnyElement {
        let ink = self.revealed.map_or(look.ink, |lit| lit.ink(look.ink, cx));
        let label = match (self.code, self.icon) {
            (true, _) => div()
                .min_w_0()
                .font_family(crate::font::mono_family(cx))
                .text_step(PX_12)
                .text_color(look.code_ink)
                .child(self.title)
                .into_any_element(),
            (false, Some(glyph)) => div()
                .flex()
                .items_center()
                .gap(px(10.))
                .text_step(look.label_size)
                .font_weight(look.label_weight)
                .text_color(ink)
                .child(Icon::new(glyph, px(16.), look.muted))
                .child(self.title)
                .into_any_element(),
            (false, None) => div()
                .text_step(look.label_size)
                .font_weight(look.label_weight)
                .text_color(ink)
                .child(self.title)
                .into_any_element(),
        };
        let below = self.below;
        div()
            .relative()
            .flex()
            .when(below.is_some(), |row| row.flex_wrap().gap_y(px(4.)))
            .map(|row| {
                if look.row_centered {
                    row.items_center()
                } else {
                    row.items_start()
                }
            })
            .gap_x(look.row_gap)
            .px(look.row_padding_x)
            .py(look.row_padding_y)
            .when_some(look.row_min_height, |row, height| row.min_h(height))
            .when(!first && look.separator_inset == Pixels::ZERO, |row| {
                row.border_t_1().border_color(look.separator)
            })
            .when(!first && look.separator_inset != Pixels::ZERO, |row| {
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(look.separator_inset)
                        .right(look.separator_inset)
                        .h(px(1.))
                        .bg(look.separator),
                )
            })
            .children(self.lead)
            .child(div().min_w_0().flex_1().child(label).when_some(
                self.description,
                |text, description| {
                    text.child(
                        div()
                            .mt(look.row_description_gap)
                            .text_step(look.row_description_size)
                            .text_color(look.muted)
                            .child(description),
                    )
                },
            ))
            .when(!self.controls.is_empty(), |row| {
                row.child(
                    div()
                        .min_w_0()
                        .when_some(look.control_max, |controls, max| {
                            controls.max_w(relative(max))
                        })
                        .flex_none()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .children(self.controls),
                )
            })
            .when_some(below, |row, below| row.child(div().w_full().child(below)))
            .children(self.revealed.map(|lit| lit.layer(Pixels::ZERO)))
            .into_any_element()
    }
}

pub struct SettingsNavItem {
    pub id: SharedString,
    pub label: SharedString,
    pub icon: Option<Glyph>,
    pub lead: Option<AnyElement>,
    pub trailing: Option<AnyElement>,
}

pub struct SettingsNavGroup {
    pub heading: Option<SharedString>,
    pub items: Vec<SettingsNavItem>,
}

type NavHandler = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SettingsNav {
    id: ElementId,
    groups: Vec<SettingsNavGroup>,
    active: SharedString,
    look: SettingsLook,
    on_select: Option<NavHandler>,
}

impl SettingsNav {
    pub fn new(
        id: impl Into<ElementId>,
        groups: Vec<SettingsNavGroup>,
        active: impl Into<SharedString>,
        look: SettingsLook,
    ) -> Self {
        Self {
            id: id.into(),
            groups,
            active: active.into(),
            look,
            on_select: None,
        }
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for SettingsNav {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = self.look;
        let focus_ring = look.nav_focus;
        let nav_id = self.id;
        let groups = self
            .groups
            .into_iter()
            .enumerate()
            .map(|(group_index, group)| {
                let rows = group.items.into_iter().map(|item| {
                    let active = item.id == self.active;
                    let ink = if active {
                        look.nav_active_ink
                    } else {
                        look.nav_ink
                    };
                    let select = self.on_select.clone();
                    let id = item.id.clone();
                    let row_id = SharedString::from(format!("{nav_id}-{id}"));
                    let focus = crate::focus::tab_stop(row_id.clone(), window, cx);
                    let probe = crate::locator::locator(
                        cx,
                        crate::locator::Target::Press,
                        Some(format!("{nav_id}-{id}").into()),
                        item.label.clone(),
                    );
                    let current = active
                        .then(|| {
                            crate::locator::surface(
                                cx,
                                format!("{nav_id}-current-{id}"),
                                item.label.clone(),
                            )
                        })
                        .flatten();
                    let selected = active
                        .then(|| {
                            crate::locator::surface(cx, "settings-current", item.label.clone())
                        })
                        .flatten();
                    div()
                        .id(row_id)
                        .debug_selector(|| format!("{nav_id}-{}", item.id))
                        .named(Role::Button, item.label.clone())
                        .aria_selected(active)
                        .track_button(&focus)
                        .focus_visible(move |style| {
                            style.outline(focus_ring.width, focus_ring.offset, focus_ring.color)
                        })
                        .relative()
                        .group(crate::row_fill::ROW_FILL_GROUP)
                        .child(
                            crate::row_fill::row_fill_at(look.nav_fill_inset)
                                .rounded(look.nav_radius)
                                .map(|fill| {
                                    if active {
                                        fill.bg(look.nav_active_fill)
                                    } else {
                                        let hover = look.nav_hover_fill;
                                        fill.group_hover(
                                            crate::row_fill::ROW_FILL_GROUP,
                                            move |fill| fill.bg(hover),
                                        )
                                    }
                                }),
                        )
                        .children(probe)
                        .children(current)
                        .children(selected)
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(look.nav_gap)
                        .when_some(look.nav_height, |row, height| row.h(height))
                        .px(look.nav_padding_x)
                        .py(look.nav_padding_y)
                        .rounded(look.nav_radius)
                        .text_step(look.nav_text_size)
                        .font_weight(look.nav_weight)
                        .text_color(ink)
                        .cursor_pointer()
                        .when(!active, |row| {
                            let hover_ink = look.nav_hover_ink;
                            row.hover(move |style| style.text_color(hover_ink))
                        })
                        .when_some(item.icon, |row, glyph| {
                            row.child(div().opacity(look.nav_icon_opacity).child(Icon::new(
                                glyph,
                                look.nav_icon,
                                ink,
                            )))
                        })
                        .children(item.lead)
                        .child(div().min_w_0().flex_1().truncate().child(item.label))
                        .children(item.trailing)
                        .when_some(select, |row, select| {
                            row.on_click(move |_, window, cx| select(&id, window, cx))
                        })
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(look.nav_row_gap)
                    .when(group_index > 0, |group| match look.nav_group_rule {
                        Some(rule) => group.pt(look.nav_group_gap).border_t_1().border_color(rule),
                        None => group,
                    })
                    .when_some(group.heading, |group, heading| {
                        group.child(
                            div()
                                .px(px(8.))
                                .pb(px(4.))
                                .text_step(look.nav_heading_size)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(look.nav_heading_ink)
                                .child(heading),
                        )
                    })
                    .children(rows)
            })
            .collect::<Vec<_>>();
        div()
            .id(nav_id.clone())
            .role(Role::Group)
            .flex()
            .flex_col()
            .gap(look.nav_group_gap)
            .children(groups)
    }
}
