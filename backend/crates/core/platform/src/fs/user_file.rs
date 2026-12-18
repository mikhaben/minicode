use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::process::user_umask;
use crate::user_files::{create_new_file, file_mode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewFileMode {
    UserUmask,
    Private,
}

#[derive(Debug)]
pub struct StagedUserFile {
    temp: PathBuf,
    target: PathBuf,
    committed: bool,
}

impl StagedUserFile {
    pub fn target(&self) -> &Path {
        &self.target
    }

    pub fn commit(mut self) -> io::Result<()> {
        fs::rename(&self.temp, &self.target)?;
        self.committed = true;
        let folder = match self.target.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        super::sync_dir(folder)
    }
}

impl Drop for StagedUserFile {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

pub fn stage_user_file(path: &Path, bytes: &[u8], new: NewFileMode) -> io::Result<StagedUserFile> {
    let (target, mode) = match fs::symlink_metadata(path) {
        Ok(meta) => {
            let target = if meta.file_type().is_symlink() {
                fs::canonicalize(path).map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!("{} is a link that doesn't resolve: {error}", path.display()),
                    )
                })?
            } else {
                path.to_owned()
            };
            let real = fs::metadata(&target)?;
            if !real.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} is not a regular file", path.display()),
                ));
            }
            (target, crate::user_files::mode(&real) & 0o777)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mode = match new {
                NewFileMode::UserUmask => file_mode(user_umask().unwrap_or(0o077)),
                NewFileMode::Private => 0o600,
            };
            (path.to_owned(), mode)
        }
        Err(error) => return Err(error),
    };
    let staged = StagedUserFile {
        temp: target.with_file_name(format!(".minicode-{}.tmp", uuid::Uuid::new_v4())),
        target,
        committed: false,
    };
    let mut file = create_new_file(&staged.temp, mode)?;
    if let Some(source) = super::open_regular(&staged.target)? {
        crate::os::copy_user_acl(&source, &file)?;
        file.set_permissions(source.metadata()?.permissions())?;
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(staged)
}
