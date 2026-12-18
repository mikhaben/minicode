use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, AppContext, AssetSource, Context, Entity, HeadlessAppContext, IntoElement,
    Render, Window, WindowAppearance,
};
use gpui_apple::AppleTextSystem;
use gpui_apple::metal_renderer::MetalHeadlessRenderer;
use minicode_ui::locator;

use crate::{Action, ReplayFailure, SCREENSHOT_SCALE, SCREENSHOT_SIZE, replay_then};

const STAGE_LIMIT: Duration = Duration::from_secs(60);
const SETTLE_LIMIT: Duration = Duration::from_secs(30);
const FRAME: Duration = Duration::from_millis(100);
const SERVER_TURN: Duration = Duration::from_millis(10);
const SETTLED_FRAMES: u32 = 10;

pub struct Capture {
    cx: HeadlessAppContext,
    window: Option<AnyWindowHandle>,
    drawn: Rc<Cell<u64>>,
}

struct Counted<V> {
    root: Entity<V>,
    drawn: Rc<Cell<u64>>,
}

impl<V: Render> Render for Counted<V> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn.set(self.drawn.get() + 1);
        locator::begin_frame(cx);
        self.root.clone()
    }
}

impl Capture {
    pub fn new(assets: impl AssetSource) -> Self {
        let cx = HeadlessAppContext::with_platform(
            Arc::new(AppleTextSystem::new()),
            Arc::new(assets),
            || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
        );
        cx.allow_parking();
        Self {
            cx,
            window: None,
            drawn: Rc::new(Cell::new(0)),
        }
    }

    pub fn app(&mut self) -> &mut HeadlessAppContext {
        &mut self.cx
    }

    pub fn open<V: Render + 'static>(
        &mut self,
        appearance: WindowAppearance,
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    ) {
        assert!(self.window.is_none(), "a capture opens one window");
        let drawn = self.drawn.clone();
        let window = self
            .cx
            .open_window(SCREENSHOT_SIZE, move |window, cx| {
                let root = cx.new(|cx| build(window, cx));
                cx.new(|_| Counted { root, drawn })
            })
            .expect("a headless window opens")
            .into();
        self.window = Some(window);
        self.cx
            .simulate_appearance_change(window, appearance)
            .expect("the headless window takes an appearance");
        self.cx.run_until_parked();
    }

    fn window(&self) -> AnyWindowHandle {
        self.window.expect("open the window before staging it")
    }

    fn located(&mut self) -> Vec<String> {
        self.cx.update(|cx| {
            locator::located(cx)
                .iter()
                .map(|located| located.label.to_string())
                .collect()
        })
    }

    fn frame(&mut self, refresh: bool) {
        let window = self.window();
        self.cx
            .update_window(window, |_, window, cx| {
                if refresh {
                    locator::begin_frame(cx);
                    window.refresh();
                }
            })
            .expect("the capture window is open");
        self.cx.run_until_parked();
        self.cx
            .update_window(window, |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .expect("the capture window is open");
        self.cx.run_until_parked();
        self.cx.advance_clock(FRAME);
        self.cx.run_until_parked();
        std::thread::sleep(SERVER_TURN);
    }

    pub fn stage(&mut self, staged: &Rc<Cell<bool>>, state: &str) {
        let started = Instant::now();
        while !staged.get() {
            if started.elapsed() > STAGE_LIMIT {
                let located = self.located();
                panic!(
                    "state {state} was not staged within {STAGE_LIMIT:?}; the last frame located {located:?}"
                );
            }
            self.frame(true);
        }
    }

    pub fn replay(&mut self, name: &str, actions: Vec<Action>) -> Result<(), ReplayFailure> {
        let result = Rc::new(RefCell::new(None));
        let done = result.clone();
        self.cx
            .update_window(self.window(), |_, window, cx| {
                replay_then(window, cx, name.to_owned(), actions, move |value, _, _| {
                    *done.borrow_mut() = Some(value);
                });
            })
            .expect("the capture window is open");
        while result.borrow().is_none() {
            self.frame(true);
        }
        result.borrow_mut().take().expect("replay completed")
    }

    pub fn until(
        &mut self,
        name: &str,
        mut ready: impl FnMut(&mut HeadlessAppContext) -> bool,
    ) -> Result<(), ReplayFailure> {
        let started = Instant::now();
        while !ready(&mut self.cx) {
            if started.elapsed() > Duration::from_secs(15) {
                return Err(ReplayFailure {
                    state: name.to_owned(),
                    step: 0,
                    message: format!("readiness took {:?}, limit 15 s", started.elapsed()),
                });
            }
            self.frame(true);
        }
        Ok(())
    }

    pub fn save_locators(&mut self, path: &Path) {
        self.cx.update(locator::start_locating);
        let frame = self
            .cx
            .update_window(self.window(), |_, window, cx| {
                locator::fresh_frame(window, cx)
                    .iter()
                    .map(|located| {
                        serde_json::json!({
                            "target": format!("{:?}", located.target),
                            "id": located.id.as_deref(), "label": located.label.as_ref(),
                            "bounds": format!("{:?}", located.bounds),
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .expect("the capture window is open");
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&frame).expect("locator JSON"),
        )
        .expect("write the locator snapshot");
    }

    pub fn save_failure(&mut self, directory: &Path) {
        self.cx.update(locator::start_locating);
        self.frame(true);
        self.save_png(&directory.join("failure.png"));
        self.save_locators(&directory.join("failure-locators.json"));
    }

    pub fn settle(&mut self, state: &str) {
        let started = Instant::now();
        let mut quiet = 0;
        let mut frames = 0u32;
        while quiet < SETTLED_FRAMES {
            assert!(
                started.elapsed() < SETTLE_LIMIT,
                "state {state} kept redrawing for {frames} frames within {SETTLE_LIMIT:?}; something animates or notifies without end, and endless motion must hold its first frame while minicode_ui::screenshot::capturing is set"
            );
            let before = self.drawn.get();
            self.frame(false);
            frames += 1;
            quiet = if self.drawn.get() == before {
                quiet + 1
            } else {
                0
            };
        }
    }

    pub fn save_png(&mut self, path: &Path) {
        let window = self.window();
        let scale = self
            .cx
            .update_window(window, |_, window, _| window.scale_factor())
            .expect("the capture window is open");
        assert_eq!(
            scale, SCREENSHOT_SCALE,
            "the headless window draws at {scale}x; the capture needs {SCREENSHOT_SCALE}x"
        );
        let image = self
            .cx
            .capture_screenshot(window)
            .expect("the Metal headless renderer draws the window");
        image
            .save_with_format(path, image::ImageFormat::Png)
            .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
    }
}
