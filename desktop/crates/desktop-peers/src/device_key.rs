use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::peers::PeerError;

const KEY_CHARS: std::ops::RangeInclusive<usize> = 22..=64;

const KEY_BYTES: usize = 16;

pub struct DeviceKey {
    path: PathBuf,
    lock: Mutex<()>,
}

pub fn key_path(data_dir: &Path, dev: bool) -> PathBuf {
    data_dir.join(if dev { "device-key-dev" } else { "device-key" })
}

impl DeviceKey {
    pub fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path,
            lock: Mutex::new(()),
        })
    }

    pub fn get(&self) -> Result<String, PeerError> {
        let _guard = self.lock.lock().map_err(storage_error)?;
        match std::fs::read_to_string(&self.path) {
            Ok(text) => {
                let key = text.trim();
                if valid(key) {
                    Ok(key.to_string())
                } else {
                    Err(storage_error(format!(
                        "{}: not a device key; expected {}–{} of A-Za-z0-9_-",
                        self.path.display(),
                        KEY_CHARS.start(),
                        KEY_CHARS.end()
                    )))
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => self.create(),
            Err(error) => Err(storage_error(format!("{}: {error}", self.path.display()))),
        }
    }

    fn create(&self) -> Result<String, PeerError> {
        let key = encode(&random_bytes()?);
        write_new(&self.path, key.as_bytes(), |file, bytes| {
            file.write_all(bytes)
        })?;
        Ok(key)
    }
}

fn write_new(
    path: &Path,
    contents: &[u8],
    write: impl Fn(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
) -> Result<(), PeerError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(storage_error)?;
    }
    let temporary = path.with_extension("tmp");
    let failed = |error: std::io::Error| {
        let _ = std::fs::remove_file(&temporary);
        storage_error(format!("{}: {error}", path.display()))
    };
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(failed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(failed)?;
    }
    write(&mut file, contents).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    drop(file);
    std::fs::rename(&temporary, path).map_err(failed)
}

fn storage_error(error: impl std::fmt::Display) -> PeerError {
    PeerError::new("unavailable", format!("Device key: {error}"))
}

fn valid(key: &str) -> bool {
    KEY_CHARS.contains(&key.len())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn random_bytes() -> Result<[u8; KEY_BYTES], PeerError> {
    let mut bytes = [0u8; KEY_BYTES];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(storage_error)?;
    Ok(bytes)
}

fn encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = chunk.iter().enumerate().fold(0u32, |value, (index, byte)| {
            value | u32::from(*byte) << (16 - 8 * index)
        });
        for index in 0..=chunk.len() {
            out.push(ALPHABET[(value >> (18 - 6 * index) & 63) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
    use super::*;

    #[test]
    fn device_key_is_created_once_private_and_namespaced() {
        let root = std::env::temp_dir().join(format!("mc-device-key-{}", uuid::Uuid::new_v4()));
        let prod = DeviceKey::new(key_path(&root, false));
        let dev = DeviceKey::new(key_path(&root, true));
        let key = prod.get().unwrap();
        assert_eq!(key.len(), 22);
        assert!(valid(&key));
        assert_eq!(prod.get().unwrap(), key);
        assert_ne!(dev.get().unwrap(), key);
        assert_eq!(
            std::fs::read_to_string(root.join("device-key")).unwrap(),
            key
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(root.join("device-key-dev"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(root.join("device-key"), "not a key!").unwrap();
        let error = prod.get().unwrap_err();
        assert!(error.message.contains("device-key"));
        assert_eq!(
            std::fs::read_to_string(root.join("device-key")).unwrap(),
            "not a key!"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_interrupted_first_write_leaves_no_key_file() {
        let root = std::env::temp_dir().join(format!("mc-device-key-{}", uuid::Uuid::new_v4()));
        let path = key_path(&root, false);
        let error = write_new(&path, b"partial", |_, _| {
            Err(std::io::Error::other("disk full"))
        })
        .unwrap_err();
        assert!(error.message.contains("disk full"));
        assert!(!path.exists());
        assert!(!path.with_extension("tmp").exists());
        let key = DeviceKey::new(path.clone()).get().unwrap();
        assert!(valid(&key));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), key);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn base64url_matches_rfc_4648_vectors() {
        assert_eq!(encode(b"f"), "Zg");
        assert_eq!(encode(b"fo"), "Zm8");
        assert_eq!(encode(b"foo"), "Zm9v");
        assert_eq!(encode(&[0xfb, 0xff]), "-_8");
        assert_eq!(encode(&[0u8; KEY_BYTES]).len(), 22);
    }
}
