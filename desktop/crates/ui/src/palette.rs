use crate::focus::ButtonStop;
use crate::menu::picker::{
    PickerActivity, PickerList, picker_detail, picker_header, picker_line_row, picker_mark,
    picker_panel, picker_row, picker_search, picker_title,
};
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, AnyView, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    HighlightStyle, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, StyledText, Subscription,
    Window, div, prelude::FluentBuilder, px, relative,
};
use minicode_protocol::HarnessId;
use minicode_theme::{MiniTokens, RADIUS_DESKTOP, SHADOW_DIALOG, Theme};

use crate::a11y::Named;
use crate::backdrop::{Backdrop, backdrop};
use crate::field::{self, Field, FieldEvent, FieldKind};
use crate::file_icon::file_type_icon;
use crate::harness::harness_mark;
use crate::icon::{Glyph, Icon};
use crate::keycap::{Keycap, KeycapLook};

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteLook {
    picker_theme: Theme,
    pub hover_fill: Hsla,
    pub width: Pixels,
    pub radius: Pixels,
    pub fill: Hsla,
    pub border: Option<Hsla>,
    pub frost: Option<Backdrop>,
    pub shadow: Vec<gpui::BoxShadow>,
    pub list_max_height: Pixels,
    pub heading_ink: Hsla,
    pub detail_below: bool,
    pub ink: Hsla,
    pub muted: Hsla,
    pub detail: Hsla,
    pub active_fill: Hsla,
    pub highlight: Hsla,
    pub keycap: KeycapLook,
}

impl PaletteLook {
    pub fn minicode(
        theme: &Theme,
        frost_opacity: f32,
        mono_family: impl Into<SharedString>,
    ) -> Self {
        Self {
            picker_theme: *theme,
            hover_fill: theme.fill_subtle,
            width: px(560.),
            radius: RADIUS_DESKTOP.md,
            fill: theme.bg.opacity(frost_opacity),
            border: Some(theme.stroke_control),
            frost: Some(Backdrop::MINICODE_FROST),
            shadow: vec![SHADOW_DIALOG],
            list_max_height: px(380.),
            heading_ink: theme.text_tertiary,
            detail_below: false,
            ink: theme.text,
            muted: theme.text_tertiary,
            detail: theme.text_faint,
            active_fill: theme.fill_selected,
            highlight: theme.link,
            keycap: KeycapLook::minicode(theme, mono_family),
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            picker_theme: Theme {
                text: tokens.ink,
                text_tertiary: tokens.ink3,
                text_faint: tokens.ink3,
                stroke_separator: tokens.line,
                stroke_control: tokens.line2,
                fill_strong: tokens.line2,
                ..minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE)
            },
            hover_fill: tokens.sunk,
            width: px(640.),
            radius: tokens.r_xl,
            fill: tokens.overlay,
            border: None,
            frost: None,
            shadow: tokens.shadow_lg.clone(),
            list_max_height: px(520.),
            heading_ink: tokens.ink3,
            detail_below: true,
            ink: tokens.ink,
            muted: tokens.ink3,
            detail: tokens.ink2,
            active_fill: tokens.raised,
            highlight: tokens.accent,
            keycap: KeycapLook::minibot(tokens),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaletteIcon {
    Glyph(Glyph),
    File(SharedString),
    Harness(HarnessId),
}

#[derive(Clone)]
pub struct PaletteRow {
    pub key: SharedString,
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub highlights: Vec<Range<usize>>,
    pub icon: Option<PaletteIcon>,
    pub keystroke: Option<SharedString>,
}

impl PaletteRow {
    pub fn new(key: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            detail: None,
            highlights: Vec::new(),
            icon: None,
            keystroke: None,
        }
    }
}

pub struct PaletteGroup {
    pub title: Option<SharedString>,
    pub rows: Vec<PaletteRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteEvent {
    Query(String),
    Pick(SharedString),
    Submit(Option<SharedString>),
    Dismiss,
}

pub fn valid_highlights(label: &str, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    ranges
        .iter()
        .filter(|range| {
            range.start < range.end
                && range.end <= label.len()
                && label.is_char_boundary(range.start)
                && label.is_char_boundary(range.end)
        })
        .cloned()
        .collect()
}

pub fn step_active(active: usize, count: usize, delta: isize) -> usize {
    if count == 0 {
        return 0;
    }
    (active as isize + delta).rem_euclid(count as isize) as usize
}

struct StoredGroup {
    title: Option<SharedString>,
    rows: Arc<[PaletteRow]>,
    keys: Vec<SharedString>,
}

pub struct Palette {
    id: SharedString,
    field: Entity<Field>,
    header: Option<AnyView>,
    groups: Vec<StoredGroup>,
    active: usize,
    user_navigated: bool,
    activity: PickerActivity,
    look: PaletteLook,
    trap: FocusHandle,
    name: Option<SharedString>,
    list_name: Option<SharedString>,
    _field_events: Subscription,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Palette {
    pub fn new(
        id: impl Into<SharedString>,
        placeholder: impl Into<SharedString>,
        look: PaletteLook,
        cx: &mut Context<Self>,
    ) -> Self {
        let id = id.into();
        let placeholder = placeholder.into();
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder(placeholder.clone(), cx);
            field.set_label(placeholder);
            field.set_locator_id(format!("{id}-search"));
            field.set_combobox(false, cx);
            field
        });
        let events = cx.subscribe(
            &field,
            |palette: &mut Palette, field, event, cx| match event {
                FieldEvent::Changed => {
                    palette.active = 0;
                    palette.user_navigated = false;
                    let query = field.read(cx).text().to_owned();
                    cx.emit(PaletteEvent::Query(query));
                    cx.notify();
                }
                FieldEvent::Submit | FieldEvent::SubmitSecondary => palette.submit(cx),
            },
        );
        Self {
            id,
            field,
            header: None,
            groups: Vec::new(),
            active: 0,
            user_navigated: false,
            activity: PickerActivity::default(),
            look,
            trap: cx.focus_handle(),
            name: None,
            list_name: None,
            _field_events: events,
        }
    }

    pub fn set_names(
        &mut self,
        name: impl Into<SharedString>,
        list: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let name = name.into();
        if self.name.as_ref() == Some(&name) && self.list_name == list {
            return;
        }
        self.field
            .update(cx, |field, _| field.set_label(name.clone()));
        self.name = Some(name);
        self.list_name = list;
        cx.notify();
    }

    pub fn field(&self) -> &Entity<Field> {
        &self.field
    }

    pub fn set_header(&mut self, header: Option<AnyView>, cx: &mut Context<Self>) {
        if self.header.as_ref().map(AnyView::entity_id) == header.as_ref().map(AnyView::entity_id) {
            return;
        }
        self.header = header;
        cx.notify();
    }

    pub fn set_groups(&mut self, groups: Vec<PaletteGroup>, cx: &mut Context<Self>) {
        self.set_groups_with_active(groups, self.active, cx);
    }

    pub fn set_groups_with_active(
        &mut self,
        groups: Vec<PaletteGroup>,
        active: usize,
        cx: &mut Context<Self>,
    ) {
        self.groups = groups
            .into_iter()
            .map(|group| {
                let keys = group.rows.iter().map(|row| row.key.clone()).collect();
                StoredGroup {
                    title: group.title,
                    rows: Arc::from(group.rows),
                    keys,
                }
            })
            .collect();
        self.active = active.min(self.count().saturating_sub(1));
        let expanded = self.count() > 0;
        self.field
            .update(cx, |field, cx| field.set_combobox(expanded, cx));
        cx.notify();
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn has_user_navigation(&self) -> bool {
        self.user_navigated
    }

    pub fn reset_user_navigation(&mut self) {
        self.user_navigated = false;
    }

    fn count(&self) -> usize {
        self.groups.iter().map(|group| group.rows.len()).sum()
    }

    fn marked(&self) -> bool {
        let rows = || self.groups.iter().flat_map(|group| group.rows.iter());
        let marked = rows().filter(|row| row.icon.is_some()).count();
        debug_assert!(
            marked == 0 || marked == self.count(),
            "a palette gives every row an icon or none: {:?} mixes them",
            rows().map(|row| row.label.as_ref()).collect::<Vec<_>>()
        );
        marked > 0
    }

    fn key_at(&self, index: usize) -> Option<SharedString> {
        self.groups
            .iter()
            .flat_map(|group| group.rows.iter())
            .nth(index)
            .map(|row| row.key.clone())
    }

    pub fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.activity.navigation();
        if self.count() > 0 {
            self.user_navigated = true;
        }
        self.active = step_active(self.active, self.count(), delta);
        cx.notify();
    }

    fn pick_rendered(&mut self, index: usize, key: &SharedString, cx: &mut Context<Self>) {
        if self.field.read(cx).is_composing() {
            return;
        }
        if self.key_at(index).as_ref() == Some(key) {
            cx.emit(PaletteEvent::Pick(key.clone()));
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.field.read(cx).is_composing() {
            return;
        }
        cx.emit(PaletteEvent::Submit(self.key_at(self.active)));
    }

    fn row(
        &self,
        index: usize,
        row: &PaletteRow,
        marked: bool,
        look: &PaletteLook,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let highlights = valid_highlights(&row.label, &row.highlights)
            .into_iter()
            .map(|range| {
                (
                    range,
                    HighlightStyle {
                        color: Some(look.highlight),
                        ..HighlightStyle::default()
                    },
                )
            });
        let label = StyledText::new(row.label.clone()).with_highlights(highlights);
        let detail = row
            .detail
            .clone()
            .map(|detail| picker_detail(detail, theme).truncate());
        let title = if look.detail_below {
            picker_title("", theme.text)
        } else {
            div().line_height(px(18.))
        };
        let text = if look.detail_below {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(title.truncate().child(label))
                .children(detail)
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(title.flex_1().min_w_0().truncate().child(label))
                .children(detail.map(|detail| detail.max_w(relative(0.45))))
                .into_any_element()
        };
        let text_selector = format!("{}-row-{index}-text", self.id);
        let text = div()
            .debug_selector(move || text_selector)
            .flex_1()
            .min_w_0()
            .flex()
            .child(text);
        let mark = row.icon.clone().map(|icon| match icon {
            PaletteIcon::Glyph(glyph) => Icon::new(glyph, px(16.), look.muted).into_any_element(),
            PaletteIcon::File(name) => file_type_icon(&name, px(16.)),
            PaletteIcon::Harness(harness) => harness_mark(&harness, px(16.), look.muted),
        });
        let selector = SharedString::from(format!("{}-row-{index}", self.id));
        let id = SharedString::from(format!("{}-row-{index}-{}", self.id, row.key));
        let name: SharedString = match &row.keystroke {
            Some(keys) => format!("{} {keys}", row.label).into(),
            None => row.label.clone(),
        };
        let state = self.activity.lit(index == self.active);
        let root = if look.detail_below {
            picker_row(id, Role::ListBoxOption, name, state, theme)
        } else {
            picker_line_row(id, Role::ListBoxOption, name, state, theme)
        };
        let key = row.key.clone();
        let fill = theme.fill_selected;
        root.debug_selector(move || selector.to_string())
            .aria_selected(index == self.active)
            .button_stop()
            .focus_visible(move |row| row.bg(fill))
            .when(marked, |root| {
                let mark_selector = format!("{}-row-{index}-icon", self.id);
                root.child(
                    picker_mark(div().children(mark))
                        .debug_selector(move || mark_selector)
                        .when(look.detail_below, |mark| mark.mt(px(1.))),
                )
            })
            .child(text)
            .when_some(row.keystroke.clone(), |row, keys| {
                row.child(Keycap::text(keys, look.keycap.clone()))
            })
            .on_mouse_move(cx.listener(move |palette, _, _, cx| {
                if palette.activity.pointer() || palette.active != index {
                    if palette.active != index {
                        palette.user_navigated = true;
                    }
                    palette.active = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |palette, _, _, cx| palette.pick_rendered(index, &key, cx)))
            .into_any_element()
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look.clone();
        let id = self.id.clone();
        let colors = Theme {
            text: look.ink,
            text_tertiary: look.detail,
            text_faint: look.heading_ink,
            fill_selected: look.active_fill,
            fill_subtle: look.hover_fill,
            ..look.picker_theme
        };
        let marked = self.marked();
        let mut index = 0;
        let groups: Vec<AnyElement> = self
            .groups
            .iter()
            .enumerate()
            .map(|(group_index, group)| {
                let first = index;
                index += group.rows.len();
                let rows = Arc::clone(&group.rows);
                let keys = group.keys.clone();
                let active = self
                    .activity
                    .is_keyboard()
                    .then_some(self.active)
                    .filter(|active| *active >= first && *active < index)
                    .map(|active| active - first);
                let owner = cx.weak_entity();
                let row_look = look.clone();
                let list = PickerList::new(
                    SharedString::from(format!("{id}-group-{group_index}")),
                    keys,
                    active,
                    px(if look.detail_below { 50. } else { 30. }),
                    move |local, _, cx| {
                        owner
                            .update(cx, |palette, cx| {
                                palette.row(
                                    first + local,
                                    &rows[local],
                                    marked,
                                    &row_look,
                                    &colors,
                                    cx,
                                )
                            })
                            .unwrap_or_else(|_| div().into_any_element())
                    },
                )
                .scrollbar_colors(crate::scrollbar::ScrollbarColors::minicode(
                    &look.picker_theme,
                ))
                .inside_panel();
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .flex_shrink_1()
                    .children(
                        group
                            .title
                            .clone()
                            .map(|title| picker_header(title, &colors)),
                    )
                    .child(list)
                    .into_any_element()
            })
            .collect();
        let search_id = id.clone();
        let search = picker_search(self.field.clone(), &colors)
            .debug_selector(move || format!("{search_id}-search"));
        let trap = self.trap.clone();
        div()
            .id(id.clone())
            .map(|card| match self.name.clone() {
                Some(name) => card.named(Role::Dialog, name),
                None => card.role(Role::Dialog),
            })
            .track_focus(&self.trap)
            .on_key_down(crate::focus::trap(trap))
            .relative()
            .children(crate::locator::surface(
                cx,
                id.clone(),
                self.field.read(cx).text().to_owned(),
            ))
            .w(look.width)
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(look.radius)
            .when_some(look.border, |card, border| {
                card.border_1().border_color(border)
            })
            .shadow(look.shadow.clone())
            .map(|card| match look.frost {
                Some(frost) => card.child(backdrop(frost, look.fill, look.radius)),
                None => card.bg(look.fill),
            })
            .capture_action(cx.listener(|palette, _: &field::Up, _, cx| {
                palette.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|palette, _: &field::Down, _, cx| {
                palette.step(1, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(PaletteEvent::Dismiss);
                }
            }))
            .child(search)
            .children(self.header.clone())
            .when(self.count() > 0, |card| {
                card.child(
                    picker_panel()
                        .id(SharedString::from(format!("{id}-list")))
                        .map(|list| match self.list_name.clone() {
                            Some(name) => list.named(Role::ListBox, name),
                            None => list.role(Role::ListBox),
                        })
                        .max_h(look.list_max_height)
                        .flex_shrink_1()
                        .min_h_0()
                        .children(groups),
                )
            })
    }
}
