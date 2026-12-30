use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

pub struct AwakeGuard {
    #[cfg(target_os = "macos")]
    id: Option<u32>,
}

impl AwakeGuard {
    #[cfg(target_os = "macos")]
    fn noop() -> AwakeGuard {
        AwakeGuard { id: None }
    }

    #[cfg(not(target_os = "macos"))]
    fn noop() -> AwakeGuard {
        AwakeGuard {}
    }
}

#[cfg(target_os = "macos")]
impl Drop for AwakeGuard {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            macos::release_assertion(id);
        }
    }
}

pub fn battery() -> io::Result<Option<Battery>> {
    if minicode_kernel::testing::test_mode() {
        return Ok(None);
    }
    #[cfg(target_os = "macos")]
    {
        macos::read_battery()
    }
    #[cfg(target_os = "linux")]
    {
        linux::read_battery(std::path::Path::new("/sys/class/power_supply"))
    }
}

pub fn stay_awake(reason: &str) -> io::Result<AwakeGuard> {
    if minicode_kernel::testing::test_mode() {
        return Ok(AwakeGuard::noop());
    }
    #[cfg(target_os = "macos")]
    {
        macos::create_assertion(reason).map(|id| AwakeGuard { id: Some(id) })
    }
    #[cfg(target_os = "linux")]
    {
        let _ = reason;
        Ok(AwakeGuard::noop())
    }
}

#[cfg(target_os = "macos")]
#[allow(
    unsafe_code,
    reason = "macOS battery reading and idle-sleep assertions are IOKit and CoreFoundation C calls"
)]
mod macos {
    use std::ffi::c_void;
    use std::io;

    use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
    use objc2_io_kit::{
        IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty,
        IOServiceGetMatchingServices, IOServiceMatching, io_object_t, kIOMainPortDefault,
        kIOReturnSuccess,
    };

    use super::Battery;

    const IOPM_ASSERTION_LEVEL_ON: u32 = 255;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            assertion_type: *const CFString,
            assertion_level: u32,
            assertion_name: *const CFString,
            assertion_id: *mut u32,
        ) -> i32;
        fn IOPMAssertionRelease(assertion_id: u32) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(boolean: *const c_void) -> bool;
    }

    struct Held(io_object_t);

    impl Drop for Held {
        fn drop(&mut self) {
            IOObjectRelease(self.0);
        }
    }

    pub(super) fn read_battery() -> io::Result<Option<Battery>> {
        let matching = unsafe { IOServiceMatching(c"AppleSmartBattery".as_ptr()) }
            .ok_or_else(|| io::Error::other("IOServiceMatching(AppleSmartBattery) failed"))?;
        let mut iterator = 0;
        let status = unsafe {
            IOServiceGetMatchingServices(
                kIOMainPortDefault,
                Some(CFRetained::<CFDictionary>::from(&*matching)),
                &mut iterator,
            )
        };
        if status != kIOReturnSuccess {
            return Err(io::Error::other(format!(
                "IOServiceGetMatchingServices(AppleSmartBattery) returned {status}"
            )));
        }
        let iterator = Held(iterator);
        let entry = IOIteratorNext(iterator.0);
        if entry == 0 {
            return Ok(None);
        }
        let entry = Held(entry);
        let current = number_property(&entry, "CurrentCapacity")
            .ok_or_else(|| io::Error::other("AppleSmartBattery missing CurrentCapacity"))?;
        let max = number_property(&entry, "MaxCapacity")
            .ok_or_else(|| io::Error::other("AppleSmartBattery missing MaxCapacity"))?;
        if max <= 0 {
            return Err(io::Error::other(format!(
                "AppleSmartBattery reported non-positive MaxCapacity {max}"
            )));
        }
        let clamped = current.clamp(0, max);
        let percent = u8::try_from((clamped.saturating_mul(100)) / max)
            .unwrap_or(100)
            .min(100);
        let charging = bool_property(&entry, "IsCharging").unwrap_or(false)
            || bool_property(&entry, "ExternalConnected").unwrap_or(false);
        Ok(Some(Battery { percent, charging }))
    }

    pub(super) fn create_assertion(reason: &str) -> io::Result<u32> {
        let kind = CFString::from_static_str("PreventUserIdleSystemSleep");
        let name = CFString::from_str(reason);
        let mut id: u32 = 0;
        let status = unsafe {
            IOPMAssertionCreateWithName(
                (&*kind) as *const CFString,
                IOPM_ASSERTION_LEVEL_ON,
                (&*name) as *const CFString,
                &mut id,
            )
        };
        if status != kIOReturnSuccess {
            return Err(io::Error::other(format!(
                "IOPMAssertionCreateWithName failed with status {status}"
            )));
        }
        Ok(id)
    }

    pub(super) fn release_assertion(id: u32) {
        let _ = unsafe { IOPMAssertionRelease(id) };
    }

    fn property(entry: &Held, name: &'static str) -> Option<CFRetained<CFType>> {
        let key = CFString::from_static_str(name);
        unsafe { IORegistryEntryCreateCFProperty(entry.0, Some(&key), None, 0) }
    }

    fn number_property(entry: &Held, name: &'static str) -> Option<i64> {
        property(entry, name)?.downcast::<CFNumber>().ok()?.as_i64()
    }

    fn bool_property(entry: &Held, name: &'static str) -> Option<bool> {
        let value = property(entry, name)?;
        let ptr = (&*value) as *const CFType as *const c_void;
        let is_bool = unsafe { CFGetTypeID(ptr) == CFBooleanGetTypeID() };
        is_bool.then(|| unsafe { CFBooleanGetValue(ptr) })
    }
}

#[cfg(any(target_os = "linux", test))]
mod linux {
    use std::io;
    use std::path::Path;

    use super::Battery;

    pub(super) fn read_battery(root: &Path) -> io::Result<Option<Battery>> {
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut paths: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        paths.sort();
        for device in paths {
            let kind = match std::fs::read_to_string(device.join("type")) {
                Ok(kind) => kind,
                Err(_) => continue,
            };
            if kind.trim() != "Battery" {
                continue;
            }
            let capacity = std::fs::read_to_string(device.join("capacity"))?;
            let percent = capacity
                .trim()
                .parse::<u8>()
                .map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("cannot parse battery capacity: {error}"),
                    )
                })?
                .min(100);
            let status = std::fs::read_to_string(device.join("status")).unwrap_or_default();
            let charging = matches!(status.trim(), "Charging" | "Full");
            return Ok(Some(Battery { percent, charging }));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_helpers_are_inert_in_test_mode() {
        assert!(
            minicode_kernel::testing::test_mode(),
            "run with MINICODE_TEST=1"
        );
        assert_eq!(battery().unwrap(), None);
        let _guard = stay_awake("test").unwrap();
    }

    #[test]
    fn linux_sysfs_battery_reader_parses_battery_and_ignores_ac() {
        let dir = tempfile::tempdir().unwrap();
        let ac = dir.path().join("AC0");
        std::fs::create_dir_all(&ac).unwrap();
        std::fs::write(ac.join("type"), "Mains\n").unwrap();
        assert_eq!(linux::read_battery(dir.path()).unwrap(), None);

        let bat = dir.path().join("BAT0");
        std::fs::create_dir_all(&bat).unwrap();
        std::fs::write(bat.join("type"), "Battery\n").unwrap();
        std::fs::write(bat.join("capacity"), "42\n").unwrap();
        std::fs::write(bat.join("status"), "Discharging\n").unwrap();
        assert_eq!(
            linux::read_battery(dir.path()).unwrap(),
            Some(Battery {
                percent: 42,
                charging: false,
            })
        );
        std::fs::write(bat.join("status"), "Charging\n").unwrap();
        assert_eq!(
            linux::read_battery(dir.path()).unwrap(),
            Some(Battery {
                percent: 42,
                charging: true,
            })
        );
    }
}
