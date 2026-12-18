use alacritty_terminal::selection::SelectionType;
use gpui::{Pixels, Point, Size};

pub use alacritty_terminal::index::Side;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Geometry {
    pub origin: Point<Pixels>,
    pub cell: Size<Pixels>,
    pub cols: usize,
    pub rows: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub row: usize,
    pub col: usize,
    pub side: Side,
}

pub fn selection_kind(click_count: usize) -> SelectionType {
    match click_count {
        2 => SelectionType::Semantic,
        3.. => SelectionType::Lines,
        _ => SelectionType::Simple,
    }
}

impl Geometry {
    pub fn contains(&self, position: Point<Pixels>) -> bool {
        let x = position.x - self.origin.x;
        let y = position.y - self.origin.y;
        x >= Pixels::ZERO
            && y >= Pixels::ZERO
            && x < self.cell.width * self.cols as f32
            && y < self.cell.height * self.rows as f32
    }

    pub fn hit(&self, position: Point<Pixels>) -> Hit {
        if self.cell.width <= Pixels::ZERO || self.cell.height <= Pixels::ZERO {
            return Hit {
                row: 0,
                col: 0,
                side: Side::Left,
            };
        }
        let x = ((position.x - self.origin.x) / self.cell.width).max(0.);
        let y = ((position.y - self.origin.y) / self.cell.height).max(0.);
        Hit {
            row: (y as usize).min(self.rows.saturating_sub(1)),
            col: (x as usize).min(self.cols.saturating_sub(1)),
            side: if x.fract() < 0.5 {
                Side::Left
            } else {
                Side::Right
            },
        }
    }
}
