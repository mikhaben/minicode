use gpui::{Div, Pixels, Styled, div, px};

pub const ROW_FILL_INSET: Pixels = px(1.);

pub fn row_fill() -> Div {
    row_fill_at(ROW_FILL_INSET)
}

pub fn row_fill_at(inset: Pixels) -> Div {
    div().absolute().left_0().right_0().top(inset).bottom(inset)
}

pub const ROW_FILL_GROUP: &str = "row-fill";
