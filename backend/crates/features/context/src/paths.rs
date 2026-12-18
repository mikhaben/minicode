use std::io::{self, Read};
use std::path::{Path, PathBuf};

use minicode_platform::fs::open_regular_nonblocking;
use minicode_platform::fs::paths::expand_home;

pub(crate) use minicode_harness::shared::mcp::guard;

pub(crate) fn expand(path: &str, home: Option<&Path>) -> PathBuf {
    match home {
        Some(home) => expand_home(path, home),
        None => PathBuf::from(path),
    }
}

pub(crate) struct Bounded {
    pub bytes: Vec<u8>,
    pub size: u64,
}

pub(crate) fn read_regular(path: &Path, max: usize) -> io::Result<Bounded> {
    let file = open_regular_nonblocking(path)?;
    let size = file.metadata()?.len();
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    let size = size.max(bytes.len() as u64);
    bytes.truncate(max);
    Ok(Bounded { bytes, size })
}
