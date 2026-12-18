use std::time::Duration;

use gpui::{Pixels, Size, Window};

pub const COMPOSITE_DELAY: Duration = Duration::from_millis(400);

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum StageError {
    #[error("screenshot staging needs macOS's window server; this platform has none")]
    Unsupported,
    #[error("the window has no AppKit window to stage")]
    NoWindow,
    #[error("no screen is attached")]
    NoScreen,
    #[error("the main screen's scale is {actual}, the screenshot needs {required}")]
    Scale { actual: f64, required: f32 },
    #[error(
        "the main screen ({screen_width}x{screen_height} pt) is smaller than the {width}x{height} pt window"
    )]
    ScreenTooSmall {
        screen_width: f64,
        screen_height: f64,
        width: f32,
        height: f32,
    },
    #[error("cannot decode the backdrop image ({bytes} bytes of PNG)")]
    Backdrop { bytes: usize },
    #[error("AppKit placed the window at {actual:?}, not {expected:?} (x, y, width, height in pt)")]
    Placed {
        expected: [f64; 4],
        actual: [f64; 4],
    },
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum CaptureError {
    #[error("window capture needs macOS's window server; this platform has none")]
    Unsupported,
    #[error("the window has no AppKit window to capture")]
    NoWindow,
    #[error("CGWindowListCreateImage returned no image for window {window_number}")]
    NoImage { window_number: isize },
    #[error("cannot encode the capture of window {window_number} as PNG")]
    Encode { window_number: isize },
    #[error(
        "the window server shows window {window_number} at {shown:?}, not where AppKit placed it, {expected:?} (x, y, width, height in pt from the top left; None is off screen): something outside the app, such as Mission Control, a Spaces switch or a window manager, moved or scaled it during the capture, so nothing was written; rerun with the desktop left alone"
    )]
    Shown {
        window_number: isize,
        expected: [f64; 4],
        shown: Option<[f64; 4]>,
    },
}

pub struct ScreenshotStage {
    #[cfg(target_os = "macos")]
    pub(crate) backdrop: objc2::rc::Retained<objc2_app_kit::NSWindow>,
    #[cfg(target_os = "macos")]
    pub(crate) expected: objc2_foundation::NSRect,
}

impl ScreenshotStage {
    pub fn check_placed(&self, window: &Window) -> Result<(), StageError> {
        #[cfg(target_os = "macos")]
        return crate::macos::check_placed(window, self.expected);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = window;
            Ok(())
        }
    }
}

impl Drop for ScreenshotStage {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        self.backdrop.close();
    }
}

pub fn stage(
    window: &mut Window,
    content: Size<Pixels>,
    scale: f32,
    backdrop_png: &[u8],
) -> Result<ScreenshotStage, StageError> {
    #[cfg(target_os = "macos")]
    return crate::macos::stage_screenshot(window, content, scale, backdrop_png);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, content, scale, backdrop_png);
        Err(StageError::Unsupported)
    }
}

pub fn capture_png(window: &Window) -> Result<Vec<u8>, CaptureError> {
    #[cfg(target_os = "macos")]
    return crate::macos::capture_png(window);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        Err(CaptureError::Unsupported)
    }
}
