use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};

use super::{DiffItem, DiffView, FileLayout};

pub const CARD_GAP: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardEdge {
    pub first: bool,
    pub last: bool,
}

fn file_of(item: DiffItem) -> Option<usize> {
    match item {
        DiffItem::Header(file) | DiffItem::Message(file) | DiffItem::Row { file, .. } => Some(file),
        DiffItem::Notice(_) => None,
    }
}

pub fn card_edge(items: &[DiffItem], ix: usize) -> Option<CardEdge> {
    let file = file_of(*items.get(ix)?)?;
    let before = ix
        .checked_sub(1)
        .and_then(|at| items.get(at))
        .copied()
        .and_then(file_of);
    let after = items.get(ix + 1).copied().and_then(file_of);
    Some(CardEdge {
        first: before != Some(file),
        last: after != Some(file),
    })
}

impl DiffView {
    pub fn set_layout(&mut self, layout: FileLayout, cx: &mut Context<Self>) {
        if self.layout != layout {
            self.layout = layout;
            cx.notify();
        }
    }

    pub fn file_layout(&self) -> FileLayout {
        self.layout
    }

    pub(super) fn card_piece(&self, ix: usize, element: AnyElement, theme: &Theme) -> AnyElement {
        let edge = (self.layout == FileLayout::Cards)
            .then(|| card_edge(&self.items, ix))
            .flatten();
        let Some(edge) = edge else {
            return element;
        };
        div()
            .when(edge.first, |piece| piece.pt(px(CARD_GAP)))
            .child(
                div()
                    .overflow_hidden()
                    .border_x_1()
                    .border_color(theme.stroke_control)
                    .when(edge.first, |card| {
                        card.border_t_1().rounded_t(RADIUS_DESKTOP.sm)
                    })
                    .when(edge.last, |card| {
                        card.border_b_1().rounded_b(RADIUS_DESKTOP.sm)
                    })
                    .child(element),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_is_one_card_from_its_header_to_its_last_row() {
        let items = [
            DiffItem::Notice(0),
            DiffItem::Header(0),
            DiffItem::Row { file: 0, row: 0 },
            DiffItem::Row { file: 0, row: 1 },
            DiffItem::Header(1),
            DiffItem::Header(2),
            DiffItem::Message(2),
        ];
        let edges = (0..items.len())
            .map(|ix| card_edge(&items, ix).map(|edge| (edge.first, edge.last)))
            .collect::<Vec<_>>();
        assert_eq!(
            edges,
            [
                None,
                Some((true, false)),
                Some((false, false)),
                Some((false, true)),
                Some((true, true)),
                Some((true, false)),
                Some((false, true)),
            ]
        );
    }
}
