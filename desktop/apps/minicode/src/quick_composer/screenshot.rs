use std::process::Output;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Task};
use minicode_ui::draft_files::{Bytes, DraftFile};

pub const SCREENSHOT_NAME: &str = "Screenshot.png";
pub const SCREENSHOT_FAILED: &str = "Could not take a screenshot";
const SCREENSHOT_MIME: &str = "image/png";
const SCREENCAPTURE: &str = "/usr/sbin/screencapture";
const CAPTURES: &str = "monocode-captures";
const PANEL_GONE: Duration = Duration::from_millis(150);

pub fn capture_outcome(
    captured: Option<Vec<u8>>,
    ran: std::io::Result<Output>,
) -> Result<Option<Vec<u8>>, String> {
    if captured.is_some() {
        return Ok(captured);
    }
    let output = ran.map_err(|error| format!("{SCREENSHOT_FAILED}: {error}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() && !stderr.trim().is_empty() {
        return Err(format!("{SCREENSHOT_FAILED}: {}", stderr.trim()));
    }
    Ok(None)
}

fn capture_region() -> Result<Option<Vec<u8>>, String> {
    let folder = std::env::temp_dir().join(CAPTURES).join(format!(
        "{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&folder).map_err(|error| format!("{SCREENSHOT_FAILED}: {error}"))?;
    let path = folder.join(SCREENSHOT_NAME);
    let ran = std::process::Command::new(SCREENCAPTURE)
        .args(["-i", "-x", "-t", "png"])
        .arg(&path)
        .output();
    let captured = std::fs::read(&path).ok();
    let outcome = capture_outcome(captured, ran);
    std::fs::remove_dir_all(&folder).map_err(|error| {
        format!(
            "{SCREENSHOT_FAILED}: could not remove {}: {error}",
            folder.display()
        )
    })?;
    outcome
}

pub fn interactive(cx: &App) -> Task<Result<Option<DraftFile>, String>> {
    let executor = cx.background_executor().clone();
    cx.background_executor().spawn(async move {
        executor.timer(PANEL_GONE).await;
        Ok(capture_region()?.map(|bytes| {
            let size = bytes.len() as u64;
            DraftFile::new(
                Bytes::Held(Arc::new(bytes)),
                SCREENSHOT_NAME,
                Some(SCREENSHOT_MIME),
                size,
            )
        }))
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    use super::*;

    fn ran(code: i32, stderr: &str) -> std::io::Result<Output> {
        Ok(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        })
    }

    #[test]
    fn a_written_capture_wins_over_whatever_screencapture_printed() {
        assert_eq!(
            capture_outcome(Some(vec![1, 2]), ran(1, "warning")),
            Ok(Some(vec![1, 2]))
        );
    }

    #[test]
    fn escape_in_the_selection_is_a_quiet_cancel_not_an_error() {
        assert_eq!(capture_outcome(None, ran(1, "  ")), Ok(None));
        assert_eq!(capture_outcome(None, ran(0, "")), Ok(None));
    }

    #[test]
    fn a_failed_capture_names_screencapture_s_own_reason() {
        assert_eq!(
            capture_outcome(None, ran(1, "could not create image from display\n")),
            Err("Could not take a screenshot: could not create image from display".to_owned())
        );
        let missing = capture_outcome(
            None,
            Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
        );
        assert!(
            missing.is_err_and(|error| error.starts_with(SCREENSHOT_FAILED)),
            "a missing screencapture is an error, not a cancel"
        );
    }
}
