use std::time::Duration;

use gpui::{
    AnyElement, ElementId, Hsla, IntoElement, Pixels, Styled, Transformation, percentage, svg,
};

use crate::icon::{Glyph, HugeIcon};
use crate::motion::{Pose, Rate, looping};

pub const LOADER_PERIOD: Duration = Duration::from_secs(1);

pub fn loader(id: impl Into<ElementId>, size: Pixels, ink: Hsla) -> AnyElement {
    let path = Glyph::from(HugeIcon::Loader).asset_path(crate::icon::HUGEICONS_STROKE);
    looping(id, LOADER_PERIOD, Rate::Smooth, move |pose| {
        let icon = svg().path(path).flex_none().size(size).text_color(ink);
        match pose {
            Pose::Moving(phase) => {
                icon.with_transformation(Transformation::rotate(percentage(phase)))
            }
            Pose::Still(_) => icon,
        }
    })
    .into_any_element()
}
