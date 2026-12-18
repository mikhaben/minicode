use gpui::Pixels;

pub(crate) fn line(start: Pixels, length: Pixels, index: usize, cells: usize) -> Pixels {
    start + length * (index as f32 / cells as f32)
}
