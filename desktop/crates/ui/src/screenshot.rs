use std::path::{Path, PathBuf};

use gpui::{App, Global, Window};
use minicode_platform::screenshot::{self, CaptureError};

pub struct CaptureMode;

impl Global for CaptureMode {}

pub fn enter_capture_mode(cx: &mut App) {
    cx.set_global(CaptureMode);
}

pub fn capturing(cx: &App) -> bool {
    cx.has_global::<CaptureMode>()
}

#[derive(Debug, thiserror::Error)]
pub enum ScreenshotError {
    #[error("cannot capture the window: {0}")]
    Capture(#[from] CaptureError),
    #[error("cannot write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}

pub fn save_png(window: &Window, path: &Path) -> Result<(), ScreenshotError> {
    let png = screenshot::capture_png(window)?;
    std::fs::write(path, png).map_err(|source| ScreenshotError::Write {
        path: path.to_owned(),
        source,
    })
}
