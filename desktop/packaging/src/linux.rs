use std::collections::BTreeSet;

use serde::Deserialize;

const LINUX: &str = include_str!("../linux.json");
const RPM_SONAME_SUFFIX: &str = "()(64bit)";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    soname: String,
    deb: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Certificates {
    deb: String,
    rpm: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Libraries {
    libraries: Vec<Library>,
    certificates: Certificates,
    system: Vec<String>,
}

fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'+' | b'-')
}

fn library_at(bytes: &[u8]) -> Option<usize> {
    let name = bytes
        .get(3..)?
        .iter()
        .take_while(|&&byte| name_byte(byte))
        .count();
    let mut end = 3 + name;
    if name == 0 || !bytes[end..].starts_with(b".so") {
        return None;
    }
    end += 3;
    while bytes.get(end) == Some(&b'.') {
        let digits = bytes[end + 1..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 {
            break;
        }
        end += 1 + digits;
    }
    Some(end)
}

pub fn named_libraries(binary: &[u8]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut at = 0;
    while let Some(offset) = binary[at..].windows(3).position(|window| window == b"lib") {
        let start = at + offset;
        match library_at(&binary[start..]) {
            Some(length) => {
                found.insert(String::from_utf8_lossy(&binary[start..start + length]).into_owned());
                at = start + length;
            }
            None => at = start + 1,
        }
    }
    found
}

impl Libraries {
    pub fn read() -> Result<Self, String> {
        serde_json::from_str(LINUX).map_err(|error| format!("packaging/linux.json: {error}"))
    }

    pub fn deb_depends(&self) -> Vec<String> {
        self.libraries
            .iter()
            .map(|library| library.deb.clone())
            .chain([self.certificates.deb.clone()])
            .collect()
    }

    pub fn rpm_requires(&self) -> Vec<String> {
        self.libraries
            .iter()
            .map(|library| format!("{}{RPM_SONAME_SUFFIX}", library.soname))
            .chain([self.certificates.rpm.clone()])
            .collect()
    }

    fn covers(&self, name: &str) -> bool {
        let versioned = format!("{name}.");
        self.system.iter().any(|system| system == name)
            || self
                .libraries
                .iter()
                .any(|library| library.soname == name || library.soname.starts_with(&versioned))
    }

    pub fn check(&self, executable: &str, binary: &[u8]) -> Result<(), String> {
        let unlisted: Vec<String> = named_libraries(binary)
            .into_iter()
            .filter(|name| !self.covers(name))
            .collect();
        if unlisted.is_empty() {
            return Ok(());
        }
        Err(format!(
            "{executable} links or loads {}, which desktop/packaging/linux.json does not list; add each with its Debian package so the deb and rpm require it",
            unlisted.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_names_are_found_inside_other_strings_with_their_versions() {
        let binary = b"\0libxcb.so.1\0xx/usr/lib/libEGL.so.1.0libwayland-egl.so\0glibc libnot.a lib.so libz.sox";
        assert_eq!(
            named_libraries(binary).into_iter().collect::<Vec<_>>(),
            [
                "libEGL.so.1.0",
                "libwayland-egl.so",
                "libxcb.so.1",
                "libz.so"
            ]
        );
    }

    #[test]
    fn a_library_the_list_lacks_is_refused_by_name() {
        let libraries = Libraries::read().expect("packaging/linux.json");
        assert_eq!(
            libraries.check(
                "minicode-native",
                b"libc.so.6\0libvulkan.so.1\0libEGL.so\0libwayland-client.so"
            ),
            Ok(())
        );
        let refused = libraries
            .check(
                "minicode-native",
                b"libxcb.so.1\0libfontconfig.so.1\0libgtk-3.so.0",
            )
            .expect_err("unlisted libraries");
        assert!(
            refused.contains("libfontconfig.so.1, libgtk-3.so.0")
                && refused.starts_with("minicode-native "),
            "{refused}"
        );
    }

    #[test]
    fn the_deb_names_packages_and_the_rpm_names_sonames() {
        let libraries = Libraries::read().expect("packaging/linux.json");
        assert!(libraries.deb_depends().contains(&"libvulkan1".to_owned()));
        assert!(
            libraries
                .rpm_requires()
                .contains(&"libvulkan.so.1()(64bit)".to_owned())
        );
        assert!(
            libraries
                .deb_depends()
                .contains(&"ca-certificates".to_owned())
        );
        assert!(
            libraries
                .rpm_requires()
                .contains(&"ca-certificates".to_owned())
        );
        assert_eq!(
            libraries.deb_depends().len(),
            libraries.rpm_requires().len()
        );
    }
}
