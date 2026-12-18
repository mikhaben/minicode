use std::fmt;
use std::path::{Path, PathBuf};

use minicode_desktop_service::service::bundled_bin;

pub const HOST_BIN: &str = "MINICODE_HOST_BIN";
pub const APPDIR: &str = "APPDIR";
pub const PAYLOAD_DIR: &str = "host-payload";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Env {
    pub host_bin: Option<PathBuf>,
    pub appdir: Option<PathBuf>,
    pub root: PathBuf,
}

fn set(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

impl Env {
    pub fn process() -> Env {
        Env {
            host_bin: set(HOST_BIN),
            appdir: set(APPDIR),
            root: PathBuf::from("/"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    MacBundle,
    AppImage,
    System,
}

impl fmt::Display for Layout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Layout::MacBundle => "app bundle",
            Layout::AppImage => "AppImage",
            Layout::System => "system install",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PayloadError {
    #[error("The {layout}'s host payload at {} is unusable: {reason}", path.display())]
    Broken {
        layout: Layout,
        path: PathBuf,
        reason: String,
    },
    #[error(
        "{} is not inside an app bundle, an AppImage or a system install, so it carries no host payload. Set {HOST_BIN} for development.",
        exe.display()
    )]
    NoLayout { exe: PathBuf },
}

fn mac_bundle(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension()? == "app")
        .then(|| contents.join("Resources").join(PAYLOAD_DIR))
}

pub fn layout_of(exe: &Path, product: &str, env: &Env) -> Option<(Layout, PathBuf)> {
    if let Some(dir) = mac_bundle(exe) {
        return Some((Layout::MacBundle, dir));
    }
    if let Some(appdir) = &env.appdir
        && exe.starts_with(appdir)
    {
        return Some((
            Layout::AppImage,
            appdir.join("usr/lib").join(product).join(PAYLOAD_DIR),
        ));
    }
    let lib = env.root.join("usr/lib").join(product);
    (exe.starts_with(env.root.join("usr/bin")) || exe.starts_with(&lib))
        .then(|| (Layout::System, lib.join(PAYLOAD_DIR)))
}

pub fn bundled_host(exe: &Path, product: &str, env: &Env) -> Result<PathBuf, PayloadError> {
    if let Some(bin) = &env.host_bin {
        return Ok(bin.clone());
    }
    let (layout, dir) = layout_of(exe, product, env).ok_or_else(|| PayloadError::NoLayout {
        exe: exe.to_owned(),
    })?;
    bundled_bin(&dir).map_err(|error| PayloadError::Broken {
        layout,
        path: dir,
        reason: error.message,
    })
}

#[cfg(test)]
mod tests;
