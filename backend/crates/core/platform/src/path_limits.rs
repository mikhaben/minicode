use std::path::Path;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PathLimits {
    pub name_max: Option<u64>,
    pub path_max: Option<u64>,
}

pub fn path_limits(path: &Path) -> PathLimits {
    let mut at = path;
    while !at.exists() {
        match at.parent() {
            Some(parent) => at = parent,
            None => break,
        }
    }
    PathLimits {
        name_max: super::unix::pathconf(at, libc::_PC_NAME_MAX),
        path_max: super::unix::pathconf(at, libc::_PC_PATH_MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_come_from_the_nearest_existing_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let here = path_limits(dir.path());
        assert!(
            here.name_max.is_some_and(|max| max > 0),
            "the sandbox's volume reports NAME_MAX: {here:?}"
        );
        assert!(
            here.path_max.is_some_and(|max| max > 0),
            "the sandbox's volume reports PATH_MAX: {here:?}"
        );
        assert_eq!(path_limits(&dir.path().join("a/b/c")), here);
    }
}
