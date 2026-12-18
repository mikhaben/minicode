use std::ffi::OsString;
use std::path::Path;

use jiff::tz::TimeZone;

use minicode_kernel::clock::ZoneSource;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::ZoneFile;

pub struct HostZone {
    pinned: Option<Result<TimeZone, BackendError>>,
}

impl HostZone {
    pub fn new(startup_tz: Option<OsString>) -> HostZone {
        HostZone {
            pinned: startup_tz.map(pinned),
        }
    }
}

impl ZoneSource for HostZone {
    fn current(&self) -> Result<TimeZone, BackendError> {
        match &self.pinned {
            Some(pinned) => pinned.clone(),
            None => host(),
        }
    }
}

fn pinned(value: OsString) -> Result<TimeZone, BackendError> {
    let value = value
        .into_string()
        .map_err(|_| invalid_tz("TZ isn't UTF-8".to_owned()))?;
    let (rest, colon) = match value.strip_prefix(':') {
        Some(rest) => (rest, true),
        None => (value.as_str(), false),
    };
    if rest.is_empty() {
        return Ok(TimeZone::UTC);
    }
    if !colon && let Ok(zone) = TimeZone::posix(rest) {
        return Ok(zone);
    }
    if rest.starts_with('/') {
        let file = minicode_platform::read_zone_file(Path::new(rest))
            .map_err(|error| invalid_tz(format!("TZ={value} can't be read: {error}")))?;
        return tzif(&file)
            .map_err(|error| invalid_tz(format!("TZ={value} isn't a TZif file: {error}")));
    }
    jiff::tz::db()
        .get(rest)
        .map_err(|error| invalid_tz(format!("TZ={value} names no known time zone: {error}")))
}

fn host() -> Result<TimeZone, BackendError> {
    let file = minicode_platform::read_host_zone().map_err(|error| {
        unavailable(format!("the host's time zone file can't be read: {error}"))
    })?;
    tzif(&file).map_err(|error| {
        unavailable(format!(
            "the host's time zone file {} isn't a TZif file: {error}",
            file.path.display()
        ))
    })
}

fn tzif(file: &ZoneFile) -> Result<TimeZone, jiff::Error> {
    let name = file
        .link
        .as_deref()
        .and_then(zone_name)
        .or_else(|| zone_name(&file.path))
        .unwrap_or_else(|| file.path.to_string_lossy().into_owned());
    TimeZone::tzif(&name, &file.bytes)
}

fn zone_name(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    let (_, name) = path.rsplit_once("zoneinfo/")?;
    (!name.is_empty()).then(|| name.to_owned())
}

fn invalid_tz(message: String) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason("time_zone_invalid")
}

fn unavailable(message: String) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message)
        .with_reason("time_zone_unavailable")
        .retryable()
}
