use std::cell::OnceCell;
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use gpui::{
    AnyElement, App, AsyncApp, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, RenderImage, Window,
};

use crate::photos::{Decoded, release_unused_image};

#[derive(Clone)]
pub(crate) struct Raster(Rc<RasterData>);

struct RasterData {
    decoded: Decoded,
    painted_in: OnceCell<AsyncApp>,
}

impl Drop for RasterData {
    fn drop(&mut self) {
        if let Some(app) = self.painted_in.get() {
            let image = self.decoded.image.clone();
            app.spawn(async move |app| app.update(|cx| release_unused_image(image, cx)))
                .detach();
        }
    }
}

impl Raster {
    fn new(decoded: Decoded) -> Self {
        Self(Rc::new(RasterData {
            decoded,
            painted_in: OnceCell::new(),
        }))
    }

    pub(crate) fn size(&self) -> (f32, f32) {
        (self.0.decoded.width, self.0.decoded.height)
    }

    pub(crate) fn image(&self) -> &Arc<RenderImage> {
        &self.0.decoded.image
    }

    fn bytes(&self) -> usize {
        self.image().as_bytes(0).map_or(0, <[u8]>::len)
    }

    pub(crate) fn retain_in_frame(self, element: impl IntoElement) -> impl IntoElement {
        FrameRaster {
            raster: self,
            element: element.into_any_element(),
        }
    }
}

pub(crate) struct Budget {
    pub(crate) name: &'static str,
    pub(crate) entries: usize,
    pub(crate) bytes: usize,
}

#[derive(Default)]
pub(crate) struct RasterCache {
    entries: VecDeque<(u64, Option<Raster>)>,
    live: HashMap<u64, Weak<RasterData>>,
    bytes: usize,
}

impl RasterCache {
    pub(crate) fn get(
        &mut self,
        key: u64,
        budget: Budget,
        draw: impl FnOnce() -> Option<Decoded>,
    ) -> Option<Raster> {
        if let Some(at) = self.entries.iter().position(|(id, _)| *id == key) {
            let entry = self.entries.remove(at).expect("index from this cache");
            let raster = entry.1.clone();
            self.entries.push_back(entry);
            return raster;
        }
        if let Some(raster) = self.live.get(&key).and_then(Weak::upgrade) {
            return Some(Raster(raster));
        }
        self.live.retain(|_, raster| raster.strong_count() > 0);
        let raster = draw().map(Raster::new);
        if let Some(raster) = &raster {
            self.live.insert(key, Rc::downgrade(&raster.0));
        }
        let bytes = raster.as_ref().map_or(0, Raster::bytes);
        if self.bytes + bytes > budget.bytes || self.entries.len() >= budget.entries {
            eprintln!(
                "Raster cache pressure: {name}_bytes={byte_limit}, asked for {total_bytes}, {name}_entries={entry_limit}, asked for {total_entries}",
                name = budget.name,
                byte_limit = budget.bytes,
                total_bytes = self.bytes + bytes,
                entry_limit = budget.entries,
                total_entries = self.entries.len() + 1,
            );
        }
        if bytes > budget.bytes {
            return raster;
        }
        while self.bytes + bytes > budget.bytes || self.entries.len() >= budget.entries {
            let Some(oldest) = self.entries.iter().position(|(_, entry)| {
                entry
                    .as_ref()
                    .is_none_or(|raster| Rc::strong_count(&raster.0) == 1)
            }) else {
                return raster;
            };
            let (_, removed) = self.entries.remove(oldest).expect("index from this cache");
            self.bytes -= removed.as_ref().map_or(0, Raster::bytes);
        }
        self.entries.push_back((key, raster.clone()));
        self.bytes += bytes;
        raster
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.live.retain(|_, raster| raster.strong_count() > 0);
        self.bytes = 0;
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, key: u64) -> bool {
        self.entries.iter().any(|(id, _)| *id == key)
    }
}

struct FrameRaster {
    raster: Raster,
    element: AnyElement,
}

impl IntoElement for FrameRaster {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for FrameRaster {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::NamedInteger(
            "cached-raster".into(),
            self.raster.image().id.0 as u64,
        ))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.element.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.element.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(id) = id {
            self.raster.0.painted_in.get_or_init(|| cx.to_async());
            window.with_element_state(id, |_, _| ((), self.raster.clone()));
        }
        self.element.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use gpui::{Context, ParentElement, Render, Styled, TestAppContext, div, px};
    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::photos::rgba_to_render_image;

    const KEY: u64 = 7;
    const SIDE: u32 = 64;

    struct OffscreenRaster {
        cache: Rc<RefCell<RasterCache>>,
        draws: Rc<Cell<usize>>,
        laid_out: bool,
    }

    impl Render for OffscreenRaster {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let root = div().size_full();
            if !self.laid_out {
                return root;
            }
            let draws = self.draws.clone();
            let budget = Budget {
                name: "test_cache",
                entries: 4,
                bytes: (SIDE * SIDE * 4) as usize - 1,
            };
            let raster = self
                .cache
                .borrow_mut()
                .get(KEY, budget, || {
                    draws.set(draws.get() + 1);
                    let pixels = RgbaImage::from_pixel(SIDE, SIDE, Rgba([9, 8, 7, 255]));
                    Some(Decoded::new(
                        rgba_to_render_image(pixels),
                        SIDE as f32,
                        SIDE as f32,
                    ))
                })
                .expect("rasterized");
            root.child(
                div()
                    .absolute()
                    .top(px(5000.))
                    .child(raster.retain_in_frame(div().size(px(SIDE as f32)))),
            )
        }
    }

    #[gpui::test]
    fn an_over_budget_raster_laid_out_off_screen_is_drawn_once_and_released_with_its_element(
        cx: &mut TestAppContext,
    ) {
        let cache = Rc::new(RefCell::new(RasterCache::default()));
        let draws = Rc::new(Cell::new(0));
        let (view, cx) = cx.add_window_view(|_, _| OffscreenRaster {
            cache: cache.clone(),
            draws: draws.clone(),
            laid_out: true,
        });
        cx.run_until_parked();
        for _ in 0..4 {
            view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        }
        assert_eq!(draws.get(), 1, "rasterizations while laid out off screen");
        assert!(!cache.borrow().contains(KEY));

        view.update(cx, |view, cx| {
            view.laid_out = false;
            cx.notify();
        });
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            view.laid_out = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(
            draws.get(),
            2,
            "a raster above the budget is released once its element goes away"
        );
    }
}
