use minicode_kernel::LogCause;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::file_name;
use super::read::{TEXT, read_text, too_large};
use crate::error::FilesError;
use minicode_kernel::testing;
use minicode_platform::fs::paths::contains_path;
use minicode_platform::user_files::{
    create_new_file, create_user_dirs, file_mode, mode, name_bytes, name_from_bytes,
    rename_no_replace, same_file, set_mode,
};

pub(crate) const COPY_BEFORE_WRITE: &str = "files.copy.before_write";

pub(crate) const RENAME_BEFORE_RENAME: &str = "files.rename.before_rename";

pub(crate) const MOVE_BEFORE_RENAME: &str = "files.move.before_rename";

fn resolve_under(parent: &Path, name: &str) -> Result<PathBuf, FilesError> {
    let invalid = |message: String| FilesError::refused("name_invalid", message);
    if name.starts_with(['/', '\\']) {
        return Err(invalid(
            "A file or folder name cannot start with a slash.".to_owned(),
        ));
    }
    let trimmed = name.trim_end_matches(['/', '\\']);
    if trimmed.trim().is_empty() || trimmed.contains('\0') {
        return Err(invalid(
            "A file or folder name must be provided.".to_owned(),
        ));
    }
    let parts: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    if parts
        .iter()
        .any(|part| *part == "." || *part == ".." || part.len() > 255)
    {
        return Err(invalid(format!(
            "The name {trimmed} is not valid as a file or folder name. Please choose a different name."
        )));
    }
    Ok(parts
        .iter()
        .fold(parent.to_owned(), |path, part| path.join(part)))
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn collision(path: &Path) -> FilesError {
    FilesError::Exists {
        name: file_name(path).to_string_lossy().into_owned(),
    }
}

fn rename_free(op: &'static str, from: &Path, to: &Path) -> Result<(), FilesError> {
    rename_no_replace(from, to).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => collision(to),
        io::ErrorKind::Unsupported => FilesError::NoReplaceUnsupported {
            op,
            path: from.to_owned(),
            source: error,
        },
        _ => FilesError::io(op, from, error),
    })
}

fn folder(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

pub(super) fn write_text(
    path: &Path,
    content: &str,
    expected: Option<&str>,
    user_umask: u32,
) -> Result<PathBuf, FilesError> {
    let size = content.len() as u64;
    if size > TEXT.max {
        return Err(too_large(&TEXT, size, "save"));
    }
    let dest = match fs::canonicalize(path) {
        Ok(real) => real,
        Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(source) => return Err(FilesError::io("save", path, source)),
    };
    let meta = fs::metadata(&dest).ok();
    if meta.as_ref().is_some_and(Metadata::is_dir) {
        return Err(FilesError::refused(
            "is_directory",
            "Cannot save text to a directory.",
        ));
    }
    if let Some(expected) = expected
        && read_text(path)? != expected
    {
        return Err(FilesError::FileChanged);
    }
    let temp = folder(&dest).join(format!(".minicode-{}.tmp", uuid::Uuid::new_v4()));
    testing::pause("files.write.after_read");
    let new_mode = meta.as_ref().map_or(file_mode(user_umask), mode);
    let file =
        create_new_file(&temp, new_mode).map_err(|source| FilesError::io("save", &temp, source))?;
    if let Err(error) = finish_save(file, content.as_bytes(), &temp, &dest, expected) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    if let Err(error) = minicode_platform::fs::sync_dir(folder(&dest)) {
        tracing::warn!(
            error_kind = %error.cause(),
            event = "files.save_sync",
            subsystem = "workspace",
            outcome = "error",
            "saved {} but cannot sync its folder: {error}",
            dest.display()
        );
    }
    Ok(path.to_owned())
}

fn finish_save(
    mut file: File,
    bytes: &[u8],
    temp: &Path,
    dest: &Path,
    expected: Option<&str>,
) -> Result<(), FilesError> {
    let failed = |source| FilesError::io("save", dest, source);
    file.write_all(bytes).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    drop(file);
    if let Some(expected) = expected
        && read_text(dest)? != expected
    {
        return Err(FilesError::FileChanged);
    }
    fs::rename(temp, dest).map_err(failed)
}

pub(super) fn create(
    parent: &Path,
    name: &str,
    is_dir: bool,
    user_umask: u32,
) -> Result<PathBuf, FilesError> {
    let dest = resolve_under(parent, name)?;
    if exists(&dest) {
        return Err(collision(&dest));
    }
    let failed = |source| FilesError::io("create", &dest, source);
    if is_dir {
        create_user_dirs(&dest, user_umask).map_err(failed)?;
    } else {
        create_user_dirs(folder(&dest), user_umask).map_err(failed)?;
        create_new_file(&dest, file_mode(user_umask)).map_err(failed)?;
    }
    Ok(dest)
}

pub(super) fn rename(path: &Path, name: &str, user_umask: u32) -> Result<PathBuf, FilesError> {
    let dest = resolve_under(folder(path), name)?;
    let from = path
        .symlink_metadata()
        .map_err(|source| FilesError::io("rename", path, source))?;
    if dest == path {
        return Ok(dest);
    }
    let failed = |source| FilesError::io("rename", path, source);
    match dest.symlink_metadata() {
        Ok(existing) if same_file(&from, &existing) => {
            let mut temp_name = OsString::from(".");
            temp_name.push(file_name(path));
            temp_name.push(format!(".minicode-rename-{}", uuid::Uuid::new_v4()));
            let temp = folder(path).join(temp_name);
            rename_free("rename", path, &temp)?;
            if let Err(error) = rename_free("rename", &temp, &dest) {
                if let Err(restore) = rename_free("rename", &temp, path) {
                    return Err(FilesError::Incomplete {
                        error: Box::new(error),
                        cleanup: Box::new(restore),
                    });
                }
                return Err(error);
            }
        }
        Ok(_) => return Err(collision(&dest)),
        Err(_) => {
            if dest.starts_with(path) {
                return Err(FilesError::refused(
                    "into_itself",
                    "Cannot move a folder into itself.",
                ));
            }
            create_user_dirs(folder(&dest), user_umask).map_err(failed)?;
            testing::pause(RENAME_BEFORE_RENAME);
            rename_free("rename", path, &dest)?;
        }
    }
    Ok(dest)
}

pub(super) fn delete(path: &Path) -> Result<PathBuf, FilesError> {
    let failed = |source| FilesError::io("delete", path, source);
    let meta = path.symlink_metadata().map_err(failed)?;
    if meta.is_dir() {
        fs::remove_dir_all(path).map_err(failed)?;
    } else {
        fs::remove_file(path).map_err(failed)?;
    }
    Ok(path.to_owned())
}

fn check_transfer(op: &'static str, source: &Path, parent: &Path) -> Result<(), FilesError> {
    let source_meta = fs::metadata(source).map_err(|error| FilesError::io(op, source, error))?;
    let parent_meta = fs::metadata(parent).map_err(|error| FilesError::io(op, parent, error))?;
    if !parent_meta.is_dir() {
        return Err(FilesError::refused(
            "not_a_directory",
            format!("{} is not a folder", parent.display()),
        ));
    }
    if source_meta.is_dir() && contains_path(source, parent) {
        return Err(FilesError::refused(
            "into_itself",
            "Cannot paste a folder into itself.",
        ));
    }
    Ok(())
}

fn split_stem_ext(name: &OsStr) -> (&OsStr, &OsStr) {
    let bytes = name_bytes(name);
    match bytes.iter().rposition(|byte| *byte == b'.') {
        Some(index) if index > 0 => (
            name_from_bytes(&bytes[..index]),
            name_from_bytes(&bytes[index..]),
        ),
        _ => (name, OsStr::new("")),
    }
}

pub(super) fn copy(source: &Path, parent: &Path) -> Result<PathBuf, FilesError> {
    check_transfer("copy", source, parent)?;
    let name = file_name(source);
    let (stem, ext) = split_stem_ext(&name);
    let mut candidate = name.clone();
    let mut number = 1;
    while exists(&parent.join(&candidate)) {
        candidate = stem.to_owned();
        candidate.push(" copy");
        if number > 1 {
            candidate.push(format!(" {number}"));
        }
        candidate.push(ext);
        number += 1;
    }
    let dest = parent.join(candidate);
    testing::pause(COPY_BEFORE_WRITE);
    let mut created = false;
    match copy_tree(source, &dest, &mut Vec::new(), &mut created) {
        Ok(()) => Ok(dest),
        Err(error) if !created => Err(error),
        Err(error) => match delete(&dest) {
            Ok(_) => Err(error),
            Err(cleanup) => Err(FilesError::Incomplete {
                error: Box::new(error),
                cleanup: Box::new(cleanup),
            }),
        },
    }
}

fn copy_tree(
    source: &Path,
    dest: &Path,
    ancestors: &mut Vec<Metadata>,
    created: &mut bool,
) -> Result<(), FilesError> {
    let failed = |path: &Path, error| FilesError::io("copy", path, error);
    let meta = fs::metadata(source).map_err(|error| failed(source, error))?;
    if meta.is_dir() {
        if ancestors.iter().any(|ancestor| same_file(ancestor, &meta)) {
            return Err(FilesError::refused(
                "symlink_cycle",
                format!(
                    "Cannot copy {}: a symbolic link leads back into a folder being copied.",
                    source.display()
                ),
            ));
        }
        fs::create_dir(dest).map_err(|error| failed(dest, error))?;
        *created = true;
        let entries = fs::read_dir(source).map_err(|error| failed(source, error))?;
        ancestors.push(meta.clone());
        for entry in entries {
            let name = entry.map_err(|error| failed(source, error))?.file_name();
            copy_tree(&source.join(&name), &dest.join(&name), ancestors, created)?;
        }
        ancestors.pop();
        set_mode(dest, mode(&meta)).map_err(|error| failed(dest, error))
    } else if meta.is_file() {
        let mut input = File::open(source).map_err(|error| failed(source, error))?;
        let mut output = create_new_file(dest, mode(&meta)).map_err(|error| failed(dest, error))?;
        *created = true;
        io::copy(&mut input, &mut output)
            .map(drop)
            .map_err(|error| failed(dest, error))
    } else {
        Err(FilesError::refused(
            "unsupported_file_type",
            format!(
                "Cannot copy {}: only files and folders can be copied.",
                source.display()
            ),
        ))
    }
}

pub(super) fn move_to(source: &Path, parent: &Path) -> Result<PathBuf, FilesError> {
    check_transfer("move", source, parent)?;
    let dest = parent.join(file_name(source));
    if dest == source || fs::canonicalize(&dest).is_ok_and(|real| real == source) {
        return Ok(source.to_owned());
    }
    if exists(&dest) {
        return Err(collision(&dest));
    }
    testing::pause(MOVE_BEFORE_RENAME);
    rename_free("move", source, &dest)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_stem_ext_keeps_dotfiles_whole() {
        assert_eq!(
            split_stem_ext(OsStr::new(".env")),
            (OsStr::new(".env"), OsStr::new(""))
        );
        assert_eq!(
            split_stem_ext(OsStr::new("a.b.md")),
            (OsStr::new("a.b"), OsStr::new(".md"))
        );
    }

    #[test]
    fn names_stay_under_their_parent() {
        let parent = Path::new("/p");
        assert_eq!(
            resolve_under(parent, "a/b.txt/").unwrap(),
            Path::new("/p/a/b.txt")
        );
        let long = "x".repeat(256);
        for bad in ["/abs", "\\abs", "  ", "a/../b", "./a", long.as_str()] {
            let error = resolve_under(parent, bad).unwrap_err();
            assert!(
                matches!(
                    error,
                    FilesError::Refused {
                        reason: "name_invalid",
                        ..
                    }
                ),
                "{bad}: {error}"
            );
        }
    }
}
