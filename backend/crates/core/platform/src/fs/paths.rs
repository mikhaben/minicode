use std::path::{Component, Path, PathBuf};

pub fn canonical_path(p: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(p) {
        return real;
    }
    let absolute = std::path::absolute(p).unwrap_or_else(|_| p.to_owned());
    let mut folded = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                folded.pop();
            }
            Component::CurDir => {}
            other => folded.push(other),
        }
    }
    folded
}

pub fn contains_path(root: &Path, p: &Path) -> bool {
    canonical_path(p).starts_with(canonical_path(root))
}

pub fn expand_home(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        return home.to_owned();
    }
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct PathRefusal {
    pub reason: &'static str,
    pub message: String,
}

pub fn absolute_path(path: &str, home: &Path) -> Result<PathBuf, PathRefusal> {
    if path.is_empty() || path.contains('\0') {
        return Err(PathRefusal {
            reason: "path_invalid",
            message: "A path must be given, without NUL.".to_owned(),
        });
    }
    let expanded = expand_home(path, home);
    if !expanded.is_absolute() {
        return Err(PathRefusal {
            reason: "path_not_absolute",
            message: format!("{path} is not an absolute path"),
        });
    }
    Ok(expanded)
}

pub fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn resolve_abs(cwd: &str, home: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in expand_home(cwd, home).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}
