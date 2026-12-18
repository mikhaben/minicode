use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    Pixels, Style, Window, px, size,
};

#[derive(Clone, Default)]
pub struct MeasureCount(Rc<Cell<u32>>);

impl MeasureCount {
    pub fn take(&self) -> u32 {
        self.0.replace(0)
    }

    pub fn probe(&self) -> MeasureProbe {
        MeasureProbe(self.0.clone())
    }
}

pub struct MeasureProbe(Rc<Cell<u32>>);

impl IntoElement for MeasureProbe {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for MeasureProbe {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let calls = self.0.clone();
        let layout = window.request_measured_layout(Style::default(), move |_, _, _, _| {
            calls.set(calls.get() + 1);
            size(px(120.), px(20.))
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}
