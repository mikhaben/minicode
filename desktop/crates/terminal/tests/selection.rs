use gpui::{point, px, size};
use minicode_terminal::Emulator;
use minicode_terminal::selection::{Geometry, Side, selection_kind};

mod selection {
    use super::*;

    #[test]
    fn a_pointer_maps_to_its_cell_and_half() {
        let geometry = Geometry {
            origin: point(px(10.), px(8.)),
            cell: size(px(8.), px(16.)),
            cols: 80,
            rows: 24,
        };
        let hit = geometry.hit(point(px(10. + 8. * 3. + 6.), px(8. + 16. * 2. + 1.)));
        assert_eq!((hit.row, hit.col, hit.side), (2, 3, Side::Right));
        let far = geometry.hit(point(px(9_000.), px(-50.)));
        assert_eq!((far.row, far.col), (0, 79));
    }

    #[test]
    fn a_drag_copies_the_text_it_covers_and_a_double_click_takes_the_word() {
        let mut terminal = Emulator::new(20, 3);
        terminal.feed(b"hello world");
        let start = terminal.grid_point(0, 0);
        let end = terminal.grid_point(0, 4);
        terminal.start_selection(selection_kind(1), start, Side::Left);
        terminal.update_selection(end, Side::Right);
        assert_eq!(terminal.selection_text().as_deref(), Some("hello"));
        terminal.start_selection(selection_kind(2), terminal.grid_point(0, 7), Side::Left);
        assert_eq!(terminal.selection_text().as_deref(), Some("world"));
        assert!(terminal.snapshot().lines[0][8].selected);
    }
}
