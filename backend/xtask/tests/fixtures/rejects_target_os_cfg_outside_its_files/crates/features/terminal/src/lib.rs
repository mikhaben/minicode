
#[cfg(target_os = "macos")]
pub fn shell() -> &'static str {
    "/bin/zsh"
}

pub fn on_linux() -> bool {
    cfg!(target_os = "linux")
}
