use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{IntoElement, Styled, canvas};

use super::Editor;
use crate::Revision;

#[derive(Default)]
pub(super) struct OpenMetrics {
    painted: Rc<Cell<Option<Instant>>>,
    highlighted: Option<(Revision, Instant)>,
}

impl OpenMetrics {
    pub(super) fn highlighted(&mut self, revision: Revision) {
        self.highlighted = Some((revision, Instant::now()));
    }

    pub(super) fn paint_probe(&self) -> impl IntoElement + use<> {
        let painted = self.painted.clone();
        canvas(
            |bounds, window, _| !bounds.intersect(&window.content_mask().bounds).is_empty(),
            move |_, visible, _, _| {
                if visible && painted.get().is_none() {
                    painted.set(Some(Instant::now()));
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

impl Editor {
    pub fn first_painted_at(&self) -> Option<Instant> {
        self.open_metrics.painted.get()
    }

    pub fn highlighted_at(&self) -> Option<Instant> {
        self.open_metrics
            .highlighted
            .filter(|(revision, _)| *revision == self.model.revision())
            .map(|(_, at)| at)
    }
}
