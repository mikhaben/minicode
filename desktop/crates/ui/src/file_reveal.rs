use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use gpui::{App, Global};
use minicode_app_client::rules::file_preview::is_known_unsupported_binary_path;

pub const LOCAL_BINARY_PROBE_BYTES: usize = 8 * 1024;

pub const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else {
    "Open Containing Folder"
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalBinaryProbe {
    UnsupportedBinary { size: u64 },
    NotBinary,
    Missing,
    NotAFile,
    Unreadable(String),
}

pub fn probe_local_unsupported_binary(path: &Path) -> LocalBinaryProbe {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return LocalBinaryProbe::Missing;
        }
        Err(error) => return LocalBinaryProbe::Unreadable(error.to_string()),
    };
    if !meta.is_file() {
        return LocalBinaryProbe::NotAFile;
    }
    let size = meta.len();
    let path_str = path.to_string_lossy();
    if is_known_unsupported_binary_path(&path_str) {
        return LocalBinaryProbe::UnsupportedBinary { size };
    }
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) => return LocalBinaryProbe::Unreadable(error.to_string()),
    };
    let mut buffer = [0u8; LOCAL_BINARY_PROBE_BYTES];
    let read = match file.read(&mut buffer) {
        Ok(read) => read,
        Err(error) => return LocalBinaryProbe::Unreadable(error.to_string()),
    };
    if buffer[..read].contains(&0) {
        LocalBinaryProbe::UnsupportedBinary { size }
    } else {
        LocalBinaryProbe::NotBinary
    }
}

pub type RevealHook = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
pub struct FileRevealOverride(pub RevealHook);

impl Global for FileRevealOverride {}

pub fn reveal_local_path(path: &Path, cx: &mut App) -> Result<(), String> {
    if let Some(override_hook) = cx.try_global::<FileRevealOverride>().cloned() {
        return (override_hook.0)(path);
    }
    std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    cx.reveal_path(path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_probe_identifies_dmg_and_nul_binaries_without_flagging_utf8_or_non_utf8_text() {
        let dir = tempfile::tempdir().expect("temp dir");
        let dmg = dir.path().join("installer.dmg");
        std::fs::write(&dmg, b"fake dmg bytes").expect("write dmg");
        assert_eq!(
            probe_local_unsupported_binary(&dmg),
            LocalBinaryProbe::UnsupportedBinary { size: 14 }
        );

        let bin = dir.path().join("blob.unknown");
        std::fs::write(&bin, b"\x7fELF\0\0\0\x01").expect("write bin");
        assert_eq!(
            probe_local_unsupported_binary(&bin),
            LocalBinaryProbe::UnsupportedBinary { size: 8 }
        );

        let text = dir.path().join("notes.unregistered");
        std::fs::write(&text, "plain UTF-8 text\n").expect("write text");
        assert_eq!(
            probe_local_unsupported_binary(&text),
            LocalBinaryProbe::NotBinary
        );

        let latin1 = dir.path().join("encoded.txt");
        std::fs::write(&latin1, [0xe9, 0x61, 0x62]).expect("write latin1");
        assert_eq!(
            probe_local_unsupported_binary(&latin1),
            LocalBinaryProbe::NotBinary
        );

        assert_eq!(
            probe_local_unsupported_binary(&dir.path().join("missing.dmg")),
            LocalBinaryProbe::Missing
        );
        assert_eq!(
            probe_local_unsupported_binary(dir.path()),
            LocalBinaryProbe::NotAFile
        );
    }
}
