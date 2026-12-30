use gpui::{
    Bounds, Context, IntoElement, Pixels, Render, Styled, Window, canvas, fill, point, px, size,
};
use minicode_ui::theme::theme;

pub(super) const CHECKER: f32 = 8.;

pub(super) struct Checker;

pub(super) fn checker_cells(bounds: Bounds<Pixels>, shown: Bounds<Pixels>) -> Vec<Bounds<Pixels>> {
    let visible = bounds.intersect(&shown);
    if visible.size.width <= Pixels::ZERO || visible.size.height <= Pixels::ZERO {
        return Vec::new();
    }
    let cell = |offset: Pixels| (f32::from(offset) / CHECKER).floor() as i32;
    let first_column = cell(visible.origin.x - bounds.origin.x);
    let first_row = cell(visible.origin.y - bounds.origin.y);
    let last_column = cell(visible.right() - bounds.origin.x - px(0.001));
    let last_row = cell(visible.bottom() - bounds.origin.y - px(0.001));
    (first_row..=last_row)
        .flat_map(|row| (first_column..=last_column).map(move |column| (row, column)))
        .filter(|(row, column)| (row + column) % 2 != 0)
        .map(|(row, column)| {
            Bounds::new(
                bounds.origin + point(px(column as f32 * CHECKER), px(row as f32 * CHECKER)),
                size(px(CHECKER), px(CHECKER)),
            )
        })
        .collect()
}

impl Render for Checker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let checker = theme(cx).fill_control;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                for cell in checker_cells(bounds, window.content_mask().bounds) {
                    window.paint_quad(fill(cell, checker));
                }
            },
        )
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[test]
    fn only_the_shown_cells_are_painted_and_they_keep_the_whole_pattern() {
        let canvas = bounds(0., 0., 800., 800.);
        let whole = checker_cells(canvas, canvas);
        assert_eq!(whole.len(), 100 * 100 / 2);
        let shown = bounds(100., 100., 40., 40.);
        let clipped = checker_cells(canvas, shown);
        let partly_shown_cells_per_side = 6;
        assert_eq!(
            clipped.len(),
            partly_shown_cells_per_side * partly_shown_cells_per_side / 2
        );
        assert!(
            clipped
                .iter()
                .all(|cell| whole.contains(cell) && cell.intersects(&shown)),
            "a clipped cell is a cell of the whole pattern that shows"
        );
        assert!(checker_cells(canvas, bounds(900., 900., 10., 10.)).is_empty());
    }
}
