use super::*;
use crate::rail::{Item, RailItem, RailKey, SectionKind};
use gpui::{AnyElement, IntoElement, Pixels, Styled, prelude::*};

impl Workspace {
    pub(in crate::workspace) fn sticky_rail_header(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Pixels, AnyElement)> {
        let state = self.rail.state();
        let top = state.logical_scroll_top();
        let end = top.item_ix.min(self.rail_items.len().checked_sub(1)?);
        let index = self.rail_items[..=end]
            .iter()
            .rposition(|item| matches!(item.key, RailKey::Header(_)))?;
        let chrome = self.chrome_in_rail_list(cx);
        let pad = crate::rail::list_pad_top(chrome);
        let lead = if index == 0 && chrome {
            self.rail_chrome_height.get()
        } else {
            px(0.)
        };
        if index == top.item_ix && top.offset_in_item <= lead {
            return None;
        }
        let header = &self.rail_items[index];
        let RailItem {
            key: RailKey::Header(section),
            item:
                Item::Header {
                    kind,
                    expanded: true,
                    ..
                },
            ..
        } = header
        else {
            return None;
        };
        let pinned = matches!(kind, SectionKind::Pinned);
        let viewport = state.viewport_bounds();
        let boundary = if pinned {
            let belongs = |item: &RailItem| matches!(&item.key, RailKey::Session { section: key, .. } if key == section);
            if top.item_ix > end || (end > index && !belongs(&self.rail_items[end])) {
                return None;
            }
            let last = end
                + self.rail_items[end + 1..]
                    .iter()
                    .take_while(|item| belongs(item))
                    .count();
            state.bounds_for_item(last).map(|bounds| bounds.bottom())
        } else {
            self.rail_items
                .iter()
                .enumerate()
                .skip(end + 1)
                .find(|(_, item)| matches!(item.item, Item::Header { .. }))
                .and_then(|(index, _)| state.bounds_for_item(index))
                .map(|bounds| bounds.top())
        };
        let height = pad + px(crate::rail::HEADER_HEIGHT);
        let offset = boundary
            .map(|boundary| (boundary - viewport.top() - height).min(px(0.)))
            .unwrap_or(px(0.));
        let bottom = (offset + height).max(px(0.));
        if pinned && bottom == px(0.) {
            return None;
        }
        let look = *theme(cx);
        Some((
            bottom,
            div()
                .absolute()
                .top(offset)
                .left_0()
                .right_0()
                .pt(pad)
                .debug_selector(|| "sticky-session-heading".into())
                .occlude()
                .child(crate::rail::render_sticky_item(
                    self,
                    header,
                    self.item_unreachable(&header.item),
                    &look,
                    window,
                    cx,
                ))
                .into_any_element(),
        ))
    }
}
