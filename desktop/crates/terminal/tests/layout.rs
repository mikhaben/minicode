use gpui::{Bounds, point, px, size};
use minicode_terminal::element::fit;

#[test]
fn a_tui_rounds_up_to_cover_partial_cells_as_the_desktop_does() {
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(102.), px(55.)));
    let geometry = fit(bounds, size(px(10.), px(20.)), true);
    assert_eq!((geometry.cols, geometry.rows), (11, 3));
}
