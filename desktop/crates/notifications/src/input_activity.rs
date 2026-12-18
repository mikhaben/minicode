use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use crate::ActivityReporter;
use gpui::{
    App, DispatchPhase, IntoElement, MouseDownEvent, MouseMoveEvent, ScrollWheelEvent, Styled,
    Subscription, WindowId, canvas,
};

pub type Clock = Rc<dyn Fn() -> Instant>;
type Send = Rc<dyn Fn(&mut App)>;

pub struct InputActivity {
    reporter: RefCell<ActivityReporter>,
    fired: Rc<Cell<bool>>,
    clock: Clock,
    send: Send,
}

impl InputActivity {
    pub fn new(clock: Clock, send: impl Fn(&mut App) + 'static) -> Rc<Self> {
        let fired = Rc::new(Cell::new(false));
        let reporter = {
            let fired = fired.clone();
            ActivityReporter::new(move || fired.set(true))
        };
        Rc::new(Self {
            reporter: RefCell::new(reporter),
            fired,
            clock,
            send: Rc::new(send),
        })
    }

    pub fn input(&self, focused: bool, cx: &mut App) {
        self.reporter.borrow_mut().input((self.clock)(), focused);
        if self.fired.take() {
            (self.send)(cx);
        }
    }

    pub fn dispose(&self) {
        self.reporter.borrow_mut().dispose();
    }

    pub fn observe_keys(self: &Rc<Self>, window: WindowId, cx: &mut App) -> Subscription {
        let this = Rc::downgrade(self);
        cx.observe_keystrokes(move |_, keyed, cx| {
            if keyed.window_handle().window_id() != window {
                return;
            }
            if let Some(this) = this.upgrade() {
                this.input(keyed.is_window_active(), cx);
            }
        })
    }

    pub fn listener(self: &Rc<Self>) -> impl IntoElement {
        let this = self.clone();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let down = this.clone();
                window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        down.input(window.is_window_active(), cx);
                    }
                });
                let moved = this.clone();
                window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.input(window.is_window_active(), cx);
                    }
                });
                let wheel = this.clone();
                window.on_mouse_event(move |_: &ScrollWheelEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        wheel.input(window.is_window_active(), cx);
                    }
                });
            },
        )
        .absolute()
    }
}

impl Drop for InputActivity {
    fn drop(&mut self) {
        self.reporter.get_mut().dispose();
    }
}
