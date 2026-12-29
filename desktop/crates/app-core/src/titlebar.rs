use std::rc::Rc;

use gpui::{App, Global, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlebarGesture {
    Move,
    DoubleClick,
}

pub type TitlebarGestureSink = Rc<dyn Fn(TitlebarGesture, &mut Window)>;

pub struct TitlebarGestures(pub TitlebarGestureSink);

impl Global for TitlebarGestures {}

pub fn titlebar_mouse_down(event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App) {
    let native = cfg!(target_os = "macos")
        || (cfg!(target_os = "linux")
            && matches!(
                window.window_decorations(),
                gpui::Decorations::Client { .. }
            ));
    let gesture = match event.click_count {
        1 => TitlebarGesture::Move,
        2 => TitlebarGesture::DoubleClick,
        _ => return,
    };
    if !native {
        return;
    }
    cx.stop_propagation();
    if let Some(gestures) = cx.try_global::<TitlebarGestures>() {
        let gestures = gestures.0.clone();
        gestures(gesture, window);
        return;
    }
    match gesture {
        TitlebarGesture::Move => window.start_window_move(),
        TitlebarGesture::DoubleClick => window.titlebar_double_click(),
    }
}

pub trait TitlebarDrag: gpui::InteractiveElement + Sized {
    fn titlebar_drag(self) -> Self {
        self.on_mouse_down(gpui::MouseButton::Left, titlebar_mouse_down)
    }

    fn outside_titlebar_drag(self) -> Self {
        self.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }
}

impl<E: gpui::InteractiveElement> TitlebarDrag for E {}
