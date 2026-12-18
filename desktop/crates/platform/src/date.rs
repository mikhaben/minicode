#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
pub use linux::{SystemDateText, system_clock};
#[cfg(target_os = "macos")]
pub use macos::{SystemDateText, system_clock};

const NARROW_NO_BREAK_SPACE: char = '\u{202F}';

pub fn intl_web_compatible_spaces(text: String) -> String {
    if text.contains(NARROW_NO_BREAK_SPACE) {
        text.replace(NARROW_NO_BREAK_SPACE, " ")
    } else {
        text
    }
}
