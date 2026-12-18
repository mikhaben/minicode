use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PROCESS_START: &str = "process_start";
pub const MAIN: &str = "main";
pub const APP_READY: &str = "app_ready";
pub const WINDOW_OPENED: &str = "window_opened";
pub const FIRST_FRAME_PRESENTED: &str = "first_frame_presented";
pub const QUIT_REQUESTED: &str = "quit_requested";
pub const LINK_OPEN: &str = "link_open";
pub const PROJECTS_LISTED: &str = "projects_listed";
pub const LISTS_LOADED: &str = "lists_loaded";
pub const RESTORE_APPLIED: &str = "restore_applied";
pub const SESSION_SNAPSHOT: &str = "session_snapshot";
pub const SESSION_FIRST_FRAME: &str = "session_first_frame";

static MARKS: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());

fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
        })
}

pub fn mark(step: &'static str) {
    MARKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((step, now_us()));
}

pub fn mark_once(step: &'static str) -> bool {
    let mut marks = MARKS.lock().unwrap_or_else(PoisonError::into_inner);
    if marks.iter().any(|(marked, _)| *marked == step) {
        return false;
    }
    marks.push((step, now_us()));
    true
}

pub fn recorded() -> Vec<(&'static str, u64)> {
    MARKS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub fn to_json(marks: &[(&'static str, u64)]) -> serde_json::Value {
    serde_json::json!({
        "marks": marks
            .iter()
            .map(|(step, unix_us)| serde_json::json!({ "step": step, "unix_us": unix_us }))
            .collect::<Vec<_>>(),
    })
}

pub fn write(path: &Path) -> std::io::Result<()> {
    let marks: Vec<_> = process_start_us()
        .map(|unix_us| (PROCESS_START, unix_us))
        .into_iter()
        .chain(recorded())
        .collect();
    std::fs::write(path, format!("{}\n", to_json(&marks)))
}

#[cfg(target_os = "macos")]
#[allow(
    unsafe_code,
    reason = "proc_pidinfo fills a zeroed proc_bsdinfo of this process, sized by the call"
)]
pub fn process_start_us() -> Option<u64> {
    let pid = i32::try_from(std::process::id()).ok()?;
    let size = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let written =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (written == size).then(|| info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

#[cfg(not(target_os = "macos"))]
pub fn process_start_us() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_keep_their_order_and_serialize_as_steps_with_unix_microseconds() {
        mark("first_test_step");
        mark("second_test_step");
        let marks = recorded();
        let first = marks
            .iter()
            .position(|(step, _)| *step == "first_test_step")
            .expect("first mark recorded");
        let second = marks
            .iter()
            .position(|(step, _)| *step == "second_test_step")
            .expect("second mark recorded");
        assert!(first < second, "{marks:?}");
        assert!(marks[first].1 <= marks[second].1, "{marks:?}");
        assert!(marks[first].1 > 1_600_000_000_000_000, "{marks:?}");
        assert_eq!(
            to_json(&[("main", 7), ("app_ready", 9)]),
            serde_json::json!({ "marks": [
                { "step": "main", "unix_us": 7 },
                { "step": "app_ready", "unix_us": 9 },
            ] })
        );
    }

    #[test]
    fn a_stage_mark_keeps_its_first_time_however_often_the_stage_repeats() {
        assert!(mark_once("once_test_step"));
        let first = recorded()
            .into_iter()
            .find(|(step, _)| *step == "once_test_step")
            .expect("first stage mark recorded");
        assert!(!mark_once("once_test_step"));
        assert_eq!(
            recorded()
                .into_iter()
                .filter(|(step, _)| *step == "once_test_step")
                .collect::<Vec<_>>(),
            [first]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_process_start_precedes_the_first_mark_by_less_than_the_test_run() {
        let start = process_start_us().expect("macOS reports this process's start");
        mark("after_start_test_step");
        let (_, marked) = *recorded()
            .iter()
            .rfind(|(step, _)| *step == "after_start_test_step")
            .expect("mark recorded");
        assert!(start <= marked, "start {start} after mark {marked}");
        assert!(marked - start < 600_000_000, "start {start}, mark {marked}");
    }
}
