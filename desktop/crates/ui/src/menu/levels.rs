use gpui::{Entity, StatefulInteractiveElement};

use super::*;
use crate::a11y::Named;
use crate::popover::{Popover, PopoverOptions, Side};
use crate::type_scale::TypeScaled;

pub(super) struct Frame {
    pub id: String,
    pub anchor: Anchor,
    pub label: SharedString,
    pub width: Pixels,
    pub max_height: Option<Pixels>,
    pub submenu_max_height: Option<Pixels>,
    pub align: Align,
    pub side: Side,
    pub gap: Pixels,
    pub header: Option<AnyElement>,
    pub footer_start: Option<usize>,
    pub look: MenuLook,
    pub priority: usize,
    pub scroll: Option<gpui::ScrollHandle>,
}

fn item_height(entry: &MenuEntry) -> Option<Pixels> {
    let MenuEntry::Item(item) = entry else {
        return None;
    };
    let details = usize::from(item.hint.is_some()) + usize::from(item.status.is_some());
    Some(if details == 0 {
        px(30.)
    } else {
        px(34. + 16. * details as f32)
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "a menu entry row draws from its entry, menu state, depth, look and columns"
)]
fn entry_row(
    id: &str,
    index: usize,
    entry: MenuEntry,
    root: &Rc<Vec<MenuEntry>>,
    state: &Entity<MenuState>,
    depth: usize,
    look: MenuLook,
    columns: Columns,
    theme: &minicode_theme::Theme,
    cx: &mut App,
) -> AnyElement {
    let level = state.read(cx).levels[depth].clone();
    match entry {
        MenuEntry::Item(item) => {
            let submenu = matches!(item.action, MenuAction::Submenu(_));
            let selected = level.highlighted && level.active == Some(index);
            let wrap = item.wrap.clone();
            let hover = state.clone();
            let items = root.clone();
            let click = state.clone();
            let clicked_items = root.clone();
            let handler = Rc::new(move |window: &mut Window, cx: &mut App| {
                let handler = click.update(cx, |state, _| {
                    state.pick(&clicked_items, depth, index, false, false)
                });
                if let Some(handler) = handler {
                    handler(window, cx);
                }
                window.refresh();
            });
            let row = item_row(
                SharedString::from(format!("{id}-item-{index}")),
                item,
                selected,
                submenu.then_some(level.open == Some(index)),
                handler,
                look,
                columns,
                theme,
                cx,
            )
            .relative()
            .child(level.rows[index].probe())
            .on_hover(move |hovered, window, cx| {
                if *hovered {
                    hover.update(cx, |state, _| state.hover(&items, depth, index));
                    window.refresh();
                }
            });
            match wrap {
                Some(wrap) => wrap(row, cx),
                None => row.into_any_element(),
            }
        }
        MenuEntry::Heading(text) => {
            let selector = format!("{id}-heading-{index}");
            picker::picker_header(text, theme)
                .debug_selector(move || selector)
                .into_any_element()
        }
        MenuEntry::Separator => picker::picker_separator(theme).into_any_element(),
        MenuEntry::LockNote(text) => div()
            .mb(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .border_b_1()
            .border_color(theme.stroke_control)
            .px(ITEM_PADDING_X)
            .pb(px(8.))
            .pt(px(6.))
            .text_step(LOCK_TEXT)
            .text_color(theme.text_tertiary)
            .child(Icon::new(HugeIcon::Lock, LOCK_ICON, theme.text_tertiary))
            .child(text)
            .into_any_element(),
        MenuEntry::Content(render) => render(cx),
    }
}

pub(super) fn render(
    frame: Frame,
    root: &Rc<Vec<MenuEntry>>,
    state: &Entity<MenuState>,
    depth: usize,
    on_close: CloseHandler,
    cx: &mut App,
) -> AnyElement {
    let Frame {
        id,
        anchor,
        label,
        width,
        max_height,
        submenu_max_height,
        align,
        side,
        gap,
        header,
        footer_start,
        look,
        priority,
        scroll,
    } = frame;
    let level = state.read(cx).levels[depth].clone();
    let entries = state
        .read(cx)
        .entries_at(root, depth)
        .unwrap_or_default()
        .to_vec();
    let split = footer_start
        .filter(|_| depth == 0)
        .map_or(entries.len(), |start| start.min(entries.len()));
    let scroll_entries = &entries[..split];
    let footer_entries = &entries[split..];
    let columns = Rc::new(super::columns(scroll_entries));
    let footer_columns = super::columns(footer_entries);
    let theme = &theme(cx).clone();
    let hover = state.clone();
    let has_header = header.is_some();
    let mut rows = picker::picker_panel()
        .id(SharedString::from(format!("{id}-scroll")))
        .children(header)
        .when(has_header && look == MenuLook::Explorer, |rows| {
            rows.child(picker::picker_separator(theme))
        })
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&level.scroll);
    let mut start = 0;
    while start < scroll_entries.len() {
        let Some(height) = item_height(&scroll_entries[start]) else {
            rows = rows.child(entry_row(
                &id,
                start,
                scroll_entries[start].clone(),
                root,
                state,
                depth,
                look,
                columns[start],
                theme,
                cx,
            ));
            start += 1;
            continue;
        };
        let mut end = start + 1;
        while end < scroll_entries.len() && item_height(&scroll_entries[end]) == Some(height) {
            end += 1;
        }
        let whole_menu = start == 0 && end == scroll_entries.len();
        if end == start + 1 || !whole_menu {
            for index in start..end {
                rows = rows.child(entry_row(
                    &id,
                    index,
                    scroll_entries[index].clone(),
                    root,
                    state,
                    depth,
                    look,
                    columns[index],
                    theme,
                    cx,
                ));
            }
        } else {
            let group = scroll_entries[start..end].to_vec();
            let keys = group
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    let MenuEntry::Item(item) = entry else {
                        unreachable!()
                    };
                    SharedString::from(format!("{}:{}", start + index, item.label))
                })
                .collect();
            let active = level
                .active
                .filter(|active| level.highlighted && (start..end).contains(active))
                .map(|active| active - start);
            let root = root.clone();
            let state = state.clone();
            let colors = *theme;
            let menu_id = id.clone();
            let columns = columns.clone();
            rows = rows.child(
                picker::PickerList::new(
                    SharedString::from(format!("{id}-group-{start}")),
                    keys,
                    active,
                    height,
                    move |index, _, cx| {
                        entry_row(
                            &menu_id,
                            start + index,
                            group[index].clone(),
                            &root,
                            &state,
                            depth,
                            look,
                            columns[start + index],
                            &colors,
                            cx,
                        )
                    },
                )
                .inside_panel()
                .when_some(scroll.as_ref(), |list, scroll| list.track_scroll(scroll)),
            );
        }
        start = end;
    }
    let show_scroll = !scroll_entries.is_empty() || has_header || footer_entries.is_empty();
    let footer = footer_entries.first().cloned().map(|entry| {
        let row = entry_row(
            &id,
            split,
            entry,
            root,
            state,
            depth,
            look,
            footer_columns[0],
            theme,
            cx,
        );
        if show_scroll {
            picker::picker_footer(row, theme)
        } else {
            picker::picker_panel().flex_none().child(row)
        }
    });
    let child = level.open.and_then(|index| {
        let items = state.read(cx).entries_at(root, depth)?;
        let MenuEntry::Item(item) = items.get(index)? else {
            return None;
        };
        let frame = Frame {
            id: format!("{id}-submenu-{index}"),
            anchor: Anchor::Submenu {
                row: level.rows[index].clone(),
                surface: level.surface.clone(),
            },
            label: item.label.clone(),
            width,
            max_height: submenu_max_height,
            submenu_max_height,
            align: Align::Start,
            side: Side::Right,
            gap: px(4.),
            header: None,
            footer_start: None,
            look,
            priority,
            scroll: None,
        };
        Some(render(frame, root, state, depth + 1, on_close.clone(), cx))
    });
    let items_selector = format!("{id}-items");
    let items_id = SharedString::from(items_selector.clone());
    let body = div()
        .id(items_id)
        .debug_selector(move || items_selector.clone())
        .named(Role::Menu, label.clone())
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .children(crate::locator::surface(cx, "menu", label.clone()))
        .children(crate::locator::surface(
            cx,
            format!("menu:{label}"),
            label.clone(),
        ))
        .children(crate::locator::surface(cx, format!("{id}-items"), label))
        .when(depth == 0, |body| body.track_focus(&state.read(cx).focus))
        .on_hover(move |hovered, window, cx| {
            hover.update(cx, |state, cx| state.surface_hover(*hovered, window, cx));
        })
        .when(show_scroll, |body| {
            body.child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(rows)
                    .child(crate::scrollbar::scroll_handle_bar(
                        &level.scroll,
                        &level.scrollbar,
                        crate::scrollbar::ScrollbarColors::minicode(theme),
                    )),
            )
        })
        .children(footer);
    let mut popover = Popover::new(SharedString::from(id), anchor)
        .options(PopoverOptions {
            side,
            gap,
            align,
            width: Some(width),
            max_height,
            ..PopoverOptions::default()
        })
        .priority(priority + depth)
        .keep_on_escape()
        .track(level.surface)
        .child(body);
    if depth == 0 {
        popover = popover.on_dismiss(move |reason, window, cx| on_close(reason, window, cx));
        for child in state.read(cx).levels.iter().skip(1) {
            popover = popover.ignore(child.surface.clone());
        }
    }
    div().child(popover).children(child).into_any_element()
}
