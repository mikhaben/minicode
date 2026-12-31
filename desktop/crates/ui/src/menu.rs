mod levels;
pub mod picker;
mod state;

use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, actions, div, prelude::FluentBuilder, px,
};
use minicode_theme::{OPACITY, RADIUS_DESKTOP};

use crate::a11y::Named;
use crate::icon::{Glyph, HugeIcon, Icon};
use crate::locator::{Target, locator};
use crate::popover::{Align, Anchor, DEFAULT_GAP, Dismiss, Side};
use crate::status_dot::status_dot;
use crate::theme::theme;
use crate::type_scale::{PX_10_5, PX_11, PX_11_5, PX_12, TextStep, TypeScaled};
use state::MenuState;

actions!(
    menu,
    [
        SelectNext,
        SelectPrevious,
        SelectFirst,
        SelectLast,
        Confirm,
        OpenSubmenu,
        CloseSubmenu
    ]
);

pub const KEY_CONTEXT: &str = "ActionMenu";
pub const LAYER_PRIORITY: usize = 40;
pub const ACTION_MENU_WIDTH: Pixels = px(272.);
pub const EXPLORER_MENU_WIDTH: Pixels = px(228.);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuLook {
    #[default]
    Action,
    Explorer,
}
const SMALL_TEXT: TextStep = PX_11;
const ITEM_ICON: Pixels = px(16.);
const ITEM_PADDING_X: Pixels = px(8.);
const LOCK_TEXT: TextStep = PX_11_5;
const LOCK_ICON: Pixels = px(12.);
const BADGE_GAP: Pixels = px(6.);
const BADGE_HEIGHT: Pixels = px(18.);
const BADGE_PADDING_X: Pixels = px(6.);
const BADGE_TEXT: TextStep = PX_10_5;
const STATUS_TEXT: TextStep = PX_11_5;
const LABEL_DOT: f32 = 7.;
const LABEL_DOT_GAP: f32 = 6.;
const ROW_ACTION_HEIGHT: Pixels = px(18.);
const ROW_ACTION_PADDING_X: Pixels = px(8.);
const ITEM_TEXT_SMALLER: TextStep = PX_12;

pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrevious, context),
        KeyBinding::new("home", SelectFirst, context),
        KeyBinding::new("end", SelectLast, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new("space", Confirm, context),
        KeyBinding::new("right", OpenSubmenu, context),
        KeyBinding::new("left", CloseSubmenu, context),
    ]);
}

pub type SelectHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type Leading = Rc<dyn Fn(&App) -> AnyElement>;
type Wrap = Rc<dyn Fn(gpui::Stateful<gpui::Div>, &mut App) -> AnyElement>;

#[derive(Clone)]
enum MenuAction {
    Select(SelectHandler),
    Submenu(Vec<MenuEntry>),
}

#[derive(Clone)]
pub struct MenuStatus {
    pub word: SharedString,
    pub alert: bool,
    pub detail: Option<SharedString>,
}

#[derive(Clone)]
pub struct RowAction {
    pub label: SharedString,
    pub name: SharedString,
    pub alert: bool,
    pub on_press: SelectHandler,
}

#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    icon: Option<Glyph>,
    leading: Option<Leading>,
    wrap: Option<Wrap>,
    icon_dot: Option<Box<(gpui::Hsla, bool)>>,
    label_dot: Option<SharedString>,
    status: Option<Box<MenuStatus>>,
    row_action: Option<Box<RowAction>>,
    hint: Option<SharedString>,
    shortcut: Option<Box<SharedString>>,
    warning: Option<SharedString>,
    badge: Option<SharedString>,
    selected: Option<bool>,
    danger: bool,
    disabled: bool,
    inert: bool,
    action: MenuAction,
}

impl MenuItem {
    pub fn new(
        label: impl Into<SharedString>,
        on_select: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::with_action(label.into(), MenuAction::Select(Rc::new(on_select)))
    }

    pub fn submenu(
        label: impl Into<SharedString>,
        items: impl IntoIterator<Item = impl Into<MenuEntry>>,
    ) -> Self {
        let items: Vec<_> = items.into_iter().map(Into::into).collect();
        let disabled = items.is_empty();
        Self::with_action(label.into(), MenuAction::Submenu(items)).disabled(disabled)
    }

    fn with_action(label: SharedString, action: MenuAction) -> Self {
        Self {
            label,
            icon: None,
            leading: None,
            wrap: None,
            icon_dot: None,
            label_dot: None,
            status: None,
            row_action: None,
            hint: None,
            shortcut: None,
            warning: None,
            badge: None,
            selected: None,
            danger: false,
            disabled: false,
            inert: false,
            action,
        }
    }

    pub fn icon(mut self, glyph: impl Into<Glyph>) -> Self {
        self.icon = Some(glyph.into());
        self
    }

    pub fn leading(mut self, render: impl Fn(&App) -> AnyElement + 'static) -> Self {
        self.leading = Some(Rc::new(render));
        self
    }

    pub fn wrap(
        mut self,
        wrap: impl Fn(gpui::Stateful<gpui::Div>, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.wrap = Some(Rc::new(wrap));
        self
    }

    pub fn icon_dot(mut self, ink: gpui::Hsla, pulsing: bool) -> Self {
        self.icon_dot = Some(Box::new((ink, pulsing)));
        self
    }

    pub fn label_dot(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.label_dot = Some(tooltip.into());
        self
    }

    pub fn status(mut self, status: MenuStatus) -> Self {
        self.status = Some(Box::new(status));
        self
    }

    pub fn row_action(mut self, action: RowAction) -> Self {
        self.row_action = Some(Box::new(action));
        self
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<SharedString>) -> Self {
        self.shortcut = Some(Box::new(shortcut.into()));
        self
    }

    pub fn warning(mut self, warning: impl Into<SharedString>) -> Self {
        self.warning = Some(warning.into());
        self
    }

    pub fn badge(mut self, badge: impl Into<SharedString>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn progress(mut self) -> Self {
        self.disabled = true;
        self.inert = true;
        self
    }
}

#[derive(Clone)]
pub enum MenuEntry {
    Item(MenuItem),
    Heading(SharedString),
    Separator,
    LockNote(SharedString),
    Content(Rc<dyn Fn(&mut App) -> AnyElement>),
}

impl From<MenuItem> for MenuEntry {
    fn from(item: MenuItem) -> Self {
        MenuEntry::Item(item)
    }
}

type CloseHandler = Rc<dyn Fn(Dismiss, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ActionMenu {
    id: ElementId,
    anchor: Anchor,
    label: SharedString,
    width: Pixels,
    max_height: Option<Pixels>,
    submenu_max_height: Option<Pixels>,
    initial_active: Option<usize>,
    align: Align,
    side: Side,
    gap: Pixels,
    opened_by_keyboard: bool,
    priority: usize,
    scroll: Option<gpui::ScrollHandle>,
    look: MenuLook,
    on_close: CloseHandler,
    header: Option<AnyElement>,
    footer: Option<MenuItem>,
    entries: Vec<MenuEntry>,
}

impl ActionMenu {
    pub fn new(
        id: impl Into<ElementId>,
        anchor: Anchor,
        label: impl Into<SharedString>,
        on_close: impl Fn(Dismiss, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            anchor,
            label: label.into(),
            width: ACTION_MENU_WIDTH,
            max_height: None,
            submenu_max_height: None,
            initial_active: None,
            align: Align::End,
            side: Side::Bottom,
            gap: DEFAULT_GAP,
            opened_by_keyboard: false,
            priority: LAYER_PRIORITY,
            scroll: None,
            look: MenuLook::Action,
            on_close: Rc::new(on_close),
            header: None,
            footer: None,
            entries: Vec::new(),
        }
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    pub fn submenu_max_height(mut self, height: Pixels) -> Self {
        self.submenu_max_height = Some(height);
        self
    }

    pub fn initial_active(mut self, index: usize) -> Self {
        self.initial_active = Some(index);
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub fn side(mut self, side: Side, gap: Pixels) -> Self {
        self.side = side;
        self.gap = gap;
        self
    }

    pub fn header(mut self, header: impl IntoElement) -> Self {
        self.header = Some(header.into_any_element());
        self
    }

    pub fn footer(mut self, item: MenuItem) -> Self {
        self.footer = Some(item);
        self
    }

    pub fn explorer(mut self) -> Self {
        self.look = MenuLook::Explorer;
        self.width = EXPLORER_MENU_WIDTH;
        self
    }

    pub fn opened_by_keyboard(mut self) -> Self {
        self.opened_by_keyboard = true;
        self
    }

    pub fn above_notices(mut self) -> Self {
        self.priority = crate::notice::LAYER_PRIORITY + 1;
        self
    }

    pub fn track_scroll(mut self, scroll: &gpui::ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }

    pub fn entry(mut self, entry: impl Into<MenuEntry>) -> Self {
        self.entries.push(entry.into());
        self
    }

    pub fn entries(mut self, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        self.entries.extend(entries);
        self
    }
}

#[derive(Clone, Copy, Default)]
struct Columns {
    mark: bool,
    check: bool,
}

fn has_mark(item: &MenuItem) -> bool {
    item.icon.is_some() || item.leading.is_some()
}

fn columns(entries: &[MenuEntry]) -> Vec<Columns> {
    let mut columns = vec![Columns::default(); entries.len()];
    let mut start = 0;
    for end in 0..=entries.len() {
        if !matches!(
            entries.get(end),
            None | Some(MenuEntry::Heading(_) | MenuEntry::Separator)
        ) {
            continue;
        }
        let items: Vec<&MenuItem> = entries[start..end]
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Item(item) => Some(item),
                _ => None,
            })
            .collect();
        let marked = items.iter().filter(|item| has_mark(item)).count();
        debug_assert!(
            marked == 0 || marked == items.len(),
            "a menu section gives every row an icon or none: {:?} mixes them",
            items
                .iter()
                .map(|item| item.label.as_ref())
                .collect::<Vec<_>>()
        );
        let section = Columns {
            mark: marked > 0,
            check: items.iter().any(|item| item.selected.is_some()),
        };
        columns[start..end].fill(section);
        start = end + 1;
    }
    columns
}

fn enabled(entries: &[MenuEntry]) -> Vec<usize> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| match entry {
            MenuEntry::Item(item) if !item.disabled => Some(index),
            _ => None,
        })
        .collect()
}

fn step(enabled: &[usize], current: Option<usize>, forward: bool) -> Option<usize> {
    let count = enabled.len();
    if count == 0 {
        return None;
    }
    let position = current.and_then(|current| enabled.iter().position(|ix| *ix == current));
    let next = match (position, forward) {
        (Some(position), true) => (position + 1) % count,
        (Some(position), false) => (position + count - 1) % count,
        (None, true) => 0,
        (None, false) => count - 1,
    };
    Some(enabled[next])
}

impl RenderOnce for ActionMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scrollable_len = self.entries.len();
        let footer_start = self.footer.is_some().then_some(scrollable_len);
        let mut entries = self.entries;
        if let Some(footer) = self.footer {
            entries.push(MenuEntry::Item(footer));
        }
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            MenuState::new(
                &entries,
                self.opened_by_keyboard,
                self.initial_active,
                scrollable_len,
                cx,
            )
        });
        state.update(cx, |state, _| {
            state.sync(&entries, self.initial_active, scrollable_len)
        });
        let focus = state.read(cx).focus.clone();
        if !state.read(cx).focused {
            state.update(cx, |state, _| state.focused = true);
            window.focus(&focus, cx);
        }
        let entries = Rc::new(entries);
        let mut host = div()
            .id(SharedString::from(format!("{}-scope", self.id)))
            .absolute()
            .key_context(KEY_CONTEXT);
        for (forward, to_edge) in [(true, false), (false, false), (true, true), (false, true)] {
            let entries = entries.clone();
            let state = state.clone();
            let mover = move |window: &mut Window, cx: &mut App| {
                state.update(cx, |state, _| {
                    state.move_selection(&entries, forward, to_edge)
                });
                window.refresh();
            };
            host = match (forward, to_edge) {
                (true, false) => {
                    host.on_action(move |_: &SelectNext, window, cx| mover(window, cx))
                }
                (false, false) => {
                    host.on_action(move |_: &SelectPrevious, window, cx| mover(window, cx))
                }
                (true, true) => {
                    host.on_action(move |_: &SelectFirst, window, cx| mover(window, cx))
                }
                (false, true) => {
                    host.on_action(move |_: &SelectLast, window, cx| mover(window, cx))
                }
            };
        }
        for only_submenu in [false, true] {
            let entries = entries.clone();
            let state = state.clone();
            let activate = move |window: &mut Window, cx: &mut App| {
                let handler = state.update(cx, |state, _| state.activate(&entries, only_submenu));
                if let Some(handler) = handler {
                    handler(window, cx);
                }
                window.refresh();
            };
            host = if only_submenu {
                host.on_action(move |_: &OpenSubmenu, window, cx| activate(window, cx))
            } else {
                host.on_action(move |_: &Confirm, window, cx| activate(window, cx))
            };
        }
        let back = state.clone();
        host = host.on_action(move |_: &CloseSubmenu, window, cx| {
            back.update(cx, |state, _| {
                state.close_submenu();
            });
            window.refresh();
        });
        let escape = state.clone();
        let close = self.on_close.clone();
        host = host.on_key_down(move |event, window, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                if !escape.update(cx, |state, _| state.close_submenu()) {
                    close(Dismiss::Escape, window, cx);
                }
                window.refresh();
            }
        });
        let rendered = levels::render(
            levels::Frame {
                id: self.id.to_string(),
                anchor: self.anchor,
                label: self.label,
                width: self.width,
                max_height: self.max_height,
                submenu_max_height: self.submenu_max_height,
                align: self.align,
                side: self.side,
                gap: self.gap,
                header: self.header,
                footer_start,
                look: self.look,
                priority: self.priority,
                scroll: self.scroll,
            },
            &entries,
            &state,
            0,
            self.on_close,
            cx,
        );
        host.child(rendered)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "a menu row draws from its item, highlight, expansion, handler, look and columns"
)]
fn item_row(
    id: SharedString,
    item: MenuItem,
    highlighted: bool,
    expanded: Option<bool>,
    on_select: SelectHandler,
    look: MenuLook,
    columns: Columns,
    theme: &minicode_theme::Theme,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let explorer = look == MenuLook::Explorer;
    let tall = item.hint.is_some() || item.status.is_some();
    let dimmed = item.disabled && !item.inert;
    let ink = if dimmed && explorer {
        theme.text_faint
    } else if item.danger {
        theme.failed
    } else if explorer {
        theme.text
    } else {
        theme.text_secondary
    };
    let checked = item.selected.unwrap_or(false);
    let has_mark = has_mark(&item);
    let icon_ink = if item.danger {
        theme.failed
    } else {
        theme.text_tertiary
    };
    let hint_ink = if item.danger {
        theme.failed.opacity(0.7)
    } else {
        theme.text_tertiary
    };
    let selector = id.clone();
    let selector_base = id.to_string();
    let badge_selector = format!("{id}-badge");
    let tick_selector = format!("{id}-tick");
    let label_selector = format!("{id}-label");
    let check_selector = format!("{id}-check");
    let icon_selector = format!("{id}-icon");
    let leading_selector = icon_selector.clone();
    let shortcut_selector = format!("{id}-shortcut");
    let hint_selector = SharedString::from(format!("{id}-hint"));
    let locator = locator(
        cx,
        if item.disabled {
            Target::Surface
        } else {
            Target::Press
        },
        Some(id.clone()),
        item.label.clone(),
    );
    picker::picker_line_row(
        id,
        Role::MenuItem,
        item.label.clone(),
        if item.disabled {
            picker::PickerRowState::Disabled
        } else if highlighted {
            picker::PickerRowState::KeyboardActive
        } else {
            picker::PickerRowState::Idle
        },
        theme,
    )
    .debug_selector(move || selector.to_string())
    .when_some(expanded, |row, expanded| row.aria_expanded(expanded))
    .children(locator)
    .items_start()
    .when(tall, |row| row.py(px(8.)).font_weight(FontWeight::MEDIUM))
    .text_color(ink)
    .when(dimmed && !explorer, |row| row.opacity(OPACITY.disabled))
    .when(!item.disabled, |div| {
        div.cursor_pointer()
            .on_click(move |_, window, cx| on_select(window, cx))
    })
    .children(item.leading.map(|render| {
        picker::picker_mark(render(cx))
            .mt(px(1.))
            .debug_selector(move || leading_selector)
    }))
    .when(columns.mark && !has_mark, |row| {
        row.child(picker::picker_mark(div()).mt(px(1.)))
    })
    .when_some(item.icon, |row, glyph| {
        row.child(
            div()
                .debug_selector(move || icon_selector)
                .relative()
                .mt(px(1.))
                .flex_none()
                .child(Icon::new(glyph, ITEM_ICON, icon_ink))
                .children(item.icon_dot.map(|dot| {
                    let (ink, pulsing) = *dot;
                    status_dot(
                        SharedString::from(format!("{selector_base}-dot")),
                        ink,
                        theme.surface_modal,
                        pulsing,
                    )
                })),
        )
    })
    .child(
        div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .child(
                        div()
                            .debug_selector(move || label_selector.clone())
                            .min_w_0()
                            .truncate()
                            .child(item.label),
                    )
                    .when_some(item.label_dot, |row, tooltip| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("{selector_base}-attention")))
                                .debug_selector({
                                    let selector = format!("{selector_base}-attention");
                                    move || selector.clone()
                                })
                                .ml(px(LABEL_DOT_GAP))
                                .flex_none()
                                .size(px(LABEL_DOT))
                                .rounded_full()
                                .bg(theme.needs)
                                .tooltip(crate::tooltip::tooltip(tooltip)),
                        )
                    })
                    .when_some(item.badge, |row, badge| {
                        row.child(
                            div()
                                .debug_selector(move || badge_selector.clone())
                                .ml(BADGE_GAP)
                                .flex()
                                .flex_none()
                                .items_center()
                                .h(BADGE_HEIGHT)
                                .px(BADGE_PADDING_X)
                                .rounded(RADIUS_DESKTOP.xs)
                                .bg(theme.fill_hover)
                                .text_step(BADGE_TEXT)
                                .line_height(BADGE_TEXT.px())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .child(badge),
                        )
                    })
                    .when_some(item.warning, |row, warning| {
                        row.child(
                            div()
                                .ml(px(6.))
                                .min_w_0()
                                .truncate()
                                .text_step(SMALL_TEXT)
                                .text_color(theme.needs)
                                .child(warning),
                        )
                    }),
            )
            .when_some(item.status, |column, status| {
                column.child(
                    div()
                        .flex()
                        .min_w_0()
                        .line_height(px(16.))
                        .font_weight(FontWeight::NORMAL)
                        .text_step(STATUS_TEXT)
                        .text_color(theme.text_tertiary)
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .when(status.alert, |word| word.text_color(theme.needs))
                                .child(status.word),
                        )
                        .children(status.detail.map(|detail| {
                            div()
                                .min_w_0()
                                .truncate()
                                .child(SharedString::from(format!(" · {detail}")))
                        })),
                )
            })
            .when_some(item.hint, |column, hint| {
                column.child(
                    div()
                        .id(hint_selector)
                        .line_height(px(16.))
                        .text_step(SMALL_TEXT)
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hint_ink)
                        .truncate()
                        .tooltip(crate::tooltip::tooltip(hint.clone()))
                        .child(hint),
                )
            }),
    )
    .when_some(item.shortcut, |row, shortcut| {
        row.child(
            div()
                .debug_selector(move || shortcut_selector.clone())
                .flex_none()
                .self_center()
                .text_step(SMALL_TEXT)
                .text_color(theme.text_faint)
                .child(*shortcut),
        )
    })
    .when_some(item.selected, |row, selected| row.aria_selected(selected))
    .when(expanded.is_some(), |row| {
        row.child(Icon::new(HugeIcon::ChevronRight, ITEM_ICON, icon_ink))
    })
    .when_some(item.row_action, |row, action| {
        row.child(row_action_button(&selector_base, *action, theme, cx))
    })
    .when(columns.check, |row| {
        row.child(
            picker::picker_check(checked, theme)
                .mt(px(2.))
                .debug_selector(move || tick_selector.clone())
                .children(checked.then(|| {
                    div()
                        .absolute()
                        .inset_0()
                        .debug_selector(move || check_selector.clone())
                })),
        )
    })
}

fn row_action_button(
    row: &str,
    action: RowAction,
    theme: &minicode_theme::Theme,
    cx: &App,
) -> impl IntoElement {
    let id = SharedString::from(format!("{row}-action"));
    let (fill, hovered, ink) = if action.alert {
        (theme.needs_tint, theme.needs_soft, theme.needs)
    } else {
        (theme.fill_control, theme.fill_strong, theme.text)
    };
    let press = action.on_press.clone();
    let selector = id.clone();
    div()
        .id(id.clone())
        .debug_selector(move || selector.to_string())
        .named(Role::Button, action.name.clone())
        .children(locator(cx, Target::Press, Some(id), action.name))
        .flex()
        .flex_none()
        .items_center()
        .h(ROW_ACTION_HEIGHT)
        .px(ROW_ACTION_PADDING_X)
        .rounded(RADIUS_DESKTOP.sm)
        .bg(fill)
        .hover(move |style| style.bg(hovered))
        .text_step(ITEM_TEXT_SMALLER)
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            press(window, cx)
        })
        .child(action.label)
}
