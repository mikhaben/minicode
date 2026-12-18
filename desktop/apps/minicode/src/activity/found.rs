use gpui::canvas;

use super::*;

pub struct Found {
    pub block: String,
    pub top: Rc<Cell<Option<Pixels>>>,
}

impl Activity<'_> {
    pub(super) fn spot(&self, block_id: &str, element: AnyElement) -> AnyElement {
        let Some(found) = self.found.filter(|found| found.block == block_id) else {
            return element;
        };
        let top = found.top.clone();
        div()
            .relative()
            .min_w_0()
            .child(element)
            .child(
                canvas(
                    move |bounds, _, _| top.set(Some(bounds.origin.y)),
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_0(),
            )
            .into_any_element()
    }
}
