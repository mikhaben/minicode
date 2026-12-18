
use fx_platform::spawn;

#[allow(unsafe_code, reason = "fixture: unsafe outside the platform")]
pub fn start() {
    spawn();
}

#[cfg_attr(unix, expect(unsafe_code, reason = "fixture: weakened inside cfg_attr"))]
pub fn stop() {}
