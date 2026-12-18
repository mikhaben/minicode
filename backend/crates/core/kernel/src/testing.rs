use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const TEST_ENV: &str = "MINICODE_TEST";
const ROOT_ENV: &str = "MINICODE_TEST_ROOT";
const PAUSE_ENV: &str = "MINICODE_TEST_PAUSE";
const FAULT_ENV: &str = "MINICODE_TEST_FAULT";

const PAUSE_POLL: Duration = Duration::from_millis(20);

#[derive(Debug, thiserror::Error)]
pub enum TestModeError {
    #[error("MINICODE_TEST_ROOT is required in test mode")]
    RootMissing,
    #[error("MINICODE_TEST is not 1, so there is no test root")]
    NotTestMode,
    #[error("{path} is outside the test root {root}", path = path.display(), root = root.display())]
    OutsideRoot { path: PathBuf, root: PathBuf },
    #[error("{path} is not contained in the test root: {detail}", path = path.display())]
    NotContained { path: PathBuf, detail: String },
}

impl From<TestModeError> for super::error::BackendError {
    fn from(error: TestModeError) -> super::error::BackendError {
        super::error::BackendError::new(super::error::ErrorCode::Internal, error.to_string())
            .with_reason("test_isolation")
    }
}

struct TestEnv {
    test_mode: bool,
    root: Option<PathBuf>,
    pause: Option<String>,
    fault: Option<String>,
}

fn env() -> &'static TestEnv {
    static ENV: OnceLock<TestEnv> = OnceLock::new();
    ENV.get_or_init(|| TestEnv {
        test_mode: std::env::var_os(TEST_ENV).is_some_and(|value| value == "1"),
        root: std::env::var_os(ROOT_ENV)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
        pause: std::env::var(PAUSE_ENV).ok(),
        fault: std::env::var(FAULT_ENV).ok(),
    })
}

pub fn test_mode() -> bool {
    env().test_mode
}

pub fn external_tool(name: &str) -> Result<PathBuf, super::error::BackendError> {
    external_tool_in(
        name,
        &super::EnvMap(std::env::vars_os().collect()),
        test_mode(),
    )
}

pub fn external_tool_in(
    name: &str,
    env: &super::EnvMap,
    test: bool,
) -> Result<PathBuf, super::error::BackendError> {
    if !test {
        return Ok(PathBuf::from(name));
    }
    let variable = format!("MINICODE_{}_BINARY", name.to_ascii_uppercase());
    let path = env
        .0
        .get(std::ffi::OsStr::new(&variable))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| {
            super::error::BackendError::new(
                super::error::ErrorCode::Unavailable,
                format!("{variable} must explicitly name an absolute test executable"),
            )
        })?;
    if let Ok(resolved) = path.canonicalize()
        && !(name == "git" && path == Path::new("/usr/bin/git"))
        && resolved.file_name() != Some(std::ffi::OsStr::new("fake-harness"))
    {
        return Err(super::error::BackendError::new(
            super::error::ErrorCode::Unavailable,
            format!(
                "{variable} must name the Rust fake executable (only /usr/bin/git permits real local Git)"
            ),
        ));
    }
    Ok(path)
}

pub fn test_root() -> Result<PathBuf, TestModeError> {
    root_of(env().test_mode, env().root.as_deref())
}

pub fn user_home() -> Result<Option<PathBuf>, TestModeError> {
    home_in(std::env::home_dir(), env().test_mode, env().root.as_deref())
}

fn home_in(
    home: Option<PathBuf>,
    test_mode: bool,
    root: Option<&Path>,
) -> Result<Option<PathBuf>, TestModeError> {
    if !test_mode {
        return Ok(home);
    }
    let root = root_of(true, root)?;
    if let Some(home) = &home {
        under_root(&root, home)?;
    }
    Ok(home)
}

pub fn require_under_root(path: &Path) -> Result<(), TestModeError> {
    if !test_mode() {
        return Ok(());
    }
    under_root(&test_root()?, path)
}

pub fn require_contained(path: &Path) -> Result<(), TestModeError> {
    if !test_mode() {
        return Ok(());
    }
    contained(path, &test_root()?).map_err(|detail| TestModeError::NotContained {
        path: path.to_owned(),
        detail,
    })
}

fn contained(path: &Path, boundary: &Path) -> Result<(), String> {
    let plain = path
        .components()
        .all(|component| matches!(component, Component::RootDir | Component::Normal(_)));
    if !path.is_absolute() || !plain {
        return Err("it isn't a plain absolute path".to_owned());
    }
    let boundary = std::fs::canonicalize(boundary)
        .map_err(|error| format!("{} doesn't resolve: {error}", boundary.display()))?;
    let mut existing = path;
    loop {
        match std::fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => match existing.parent() {
                Some(parent) => existing = parent,
                None => return Err("no part of it exists".to_owned()),
            },
            Err(error) => {
                return Err(format!(
                    "{} can't be inspected: {error}",
                    existing.display()
                ));
            }
        }
    }
    let real = std::fs::canonicalize(existing)
        .map_err(|error| format!("{} doesn't resolve: {error}", existing.display()))?;
    if real.starts_with(&boundary) {
        Ok(())
    } else {
        Err(format!("it resolves to {}", real.display()))
    }
}

pub fn pause(point: &str) {
    hold(point);
}

pub fn pause_armed(point: &str) -> bool {
    let env = env();
    env.test_mode && armed(env.pause.as_deref(), point)
}

pub fn pause_each(point: &str) {
    let Some(dir) = hold(point) else {
        return;
    };
    for file in ["reached", "release"] {
        if let Err(error) = std::fs::remove_file(dir.join(format!("{point}.{file}"))) {
            eprintln!("test pause {point} not rearmed: {error}");
        }
    }
}

fn hold(point: &str) -> Option<PathBuf> {
    let env = env();
    if !env.test_mode || !armed(env.pause.as_deref(), point) {
        return None;
    }
    let dir = match test_root() {
        Ok(root) => root.join("pause"),
        Err(error) => {
            eprintln!("test pause {point} not held: {error}");
            return None;
        }
    };
    let reached = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(format!("{point}.reached")), b""));
    if let Err(error) = reached {
        eprintln!("test pause {point} not held: {error}");
        return None;
    }
    let release = dir.join(format!("{point}.release"));
    while !release.exists() {
        std::thread::sleep(PAUSE_POLL);
    }
    Some(dir)
}

pub fn fault(point: &str) -> bool {
    let env = env();
    env.test_mode && armed(env.fault.as_deref(), point)
}

fn root_of(test_mode: bool, root: Option<&Path>) -> Result<PathBuf, TestModeError> {
    if !test_mode {
        return Err(TestModeError::NotTestMode);
    }
    root.map(Path::to_owned).ok_or(TestModeError::RootMissing)
}

fn under_root(root: &Path, path: &Path) -> Result<(), TestModeError> {
    if resolve(path).starts_with(resolve(root)) {
        Ok(())
    } else {
        Err(TestModeError::OutsideRoot {
            path: path.to_owned(),
            root: root.to_owned(),
        })
    }
}

pub fn resolve(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let components: Vec<Component<'_>> = absolute.components().collect();
    for split in (1..=components.len()).rev() {
        let existing: PathBuf = components[..split].iter().collect();
        if let Ok(mut resolved) = existing.canonicalize() {
            for component in &components[split..] {
                match component {
                    Component::ParentDir => {
                        resolved.pop();
                    }
                    Component::CurDir => {}
                    other => resolved.push(other),
                }
            }
            return resolved;
        }
    }
    absolute
}

fn armed(points: Option<&str>, point: &str) -> bool {
    points.is_some_and(|points| points.split(',').any(|armed| armed.trim() == point))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mode_without_a_root_is_an_error_not_a_default() {
        let error = root_of(true, None).unwrap_err();
        assert!(matches!(error, TestModeError::RootMissing));
        assert_eq!(
            error.to_string(),
            "MINICODE_TEST_ROOT is required in test mode"
        );
        assert!(matches!(
            root_of(false, Some(Path::new("/tmp"))),
            Err(TestModeError::NotTestMode)
        ));
        assert_eq!(
            root_of(true, Some(Path::new("/tmp/root"))).unwrap(),
            Path::new("/tmp/root")
        );
    }

    #[test]
    fn the_root_guard_follows_links_and_refuses_siblings_and_escapes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();

        under_root(&root, &root.join("data/new/db")).unwrap();
        under_root(&link, &root.join("data")).unwrap();
        under_root(&root, &link.join("data")).unwrap();

        let sibling = temp.path().join("root2/data");
        match under_root(&root, &sibling) {
            Err(error @ TestModeError::OutsideRoot { .. }) => assert_eq!(
                error.to_string(),
                format!(
                    "{} is outside the test root {}",
                    sibling.display(),
                    root.display()
                )
            ),
            other => panic!("expected OutsideRoot, got {other:?}"),
        }
        assert!(under_root(&root, &root.join("data/../../elsewhere")).is_err());
        assert!(under_root(&root, &root.join("../elsewhere")).is_err());
    }

    #[test]
    fn points_are_armed_by_exact_name_in_a_list() {
        assert!(armed(Some("a.b"), "a.b"));
        assert!(armed(Some("x, a.b"), "a.b"));
        assert!(!armed(Some("a.b"), "a"));
        assert!(!armed(Some("a"), "a.b"));
        assert!(!armed(None, "a.b"));
    }
}

#[cfg(test)]
mod isolation_tests {
    use super::*;
    use crate::EnvMap;
    use crate::error::ErrorCode;

    fn injected(name: &str, value: &str) -> EnvMap {
        EnvMap(
            [(name.into(), value.into())]
                .into_iter()
                .collect::<std::collections::BTreeMap<_, _>>(),
        )
    }

    #[test]
    fn a_home_outside_the_test_root_is_refused_in_test_mode() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        std::fs::create_dir_all(root.join("home")).unwrap();
        let owner = temp.path().join("owner-home");

        match home_in(Some(owner.clone()), true, Some(&root)) {
            Err(error @ TestModeError::OutsideRoot { .. }) => {
                assert_eq!(
                    error.to_string(),
                    format!(
                        "{} is outside the test root {}",
                        owner.display(),
                        root.display()
                    )
                );
                let wire = crate::error::BackendError::from(error);
                assert_eq!(
                    (wire.code, wire.reason.as_deref()),
                    (ErrorCode::Internal, Some("test_isolation"))
                );
            }
            other => panic!("expected OutsideRoot, got {other:?}"),
        }
        assert!(matches!(
            home_in(Some(owner.clone()), true, None),
            Err(TestModeError::RootMissing)
        ));
        assert_eq!(
            home_in(Some(root.join("home")), true, Some(&root)).unwrap(),
            Some(root.join("home"))
        );
        assert_eq!(
            home_in(Some(owner.clone()), false, None).unwrap(),
            Some(owner)
        );
    }

    #[test]
    fn an_injected_tool_must_be_the_fake_or_the_receipted_git() {
        let temp = tempfile::tempdir().unwrap();
        let fake = temp.path().join("fake-harness");
        std::fs::write(&fake, b"").unwrap();
        let fake = fake.to_str().unwrap();

        assert_eq!(
            external_tool_in("ssh", &EnvMap::default(), false).unwrap(),
            Path::new("ssh")
        );
        let absent = external_tool_in("ssh", &EnvMap::default(), true).unwrap_err();
        assert_eq!(absent.code, ErrorCode::Unavailable);
        assert_eq!(
            absent.message,
            "MINICODE_SSH_BINARY must explicitly name an absolute test executable"
        );
        let relative = external_tool_in("ssh", &injected("MINICODE_SSH_BINARY", "bin/ssh"), true);
        assert_eq!(relative.unwrap_err().message, absent.message);

        let real =
            external_tool_in("ssh", &injected("MINICODE_SSH_BINARY", "/bin/sh"), true).unwrap_err();
        assert_eq!(real.code, ErrorCode::Unavailable);
        assert_eq!(
            real.message,
            "MINICODE_SSH_BINARY must name the Rust fake executable (only /usr/bin/git permits real local Git)"
        );
        let git_as_ssh = external_tool_in(
            "ssh",
            &injected("MINICODE_SSH_BINARY", "/usr/bin/git"),
            true,
        );
        assert!(git_as_ssh.is_err());
        let sh_as_git = external_tool_in("git", &injected("MINICODE_GIT_BINARY", "/bin/sh"), true);
        assert!(sh_as_git.is_err());

        assert_eq!(
            external_tool_in("ssh", &injected("MINICODE_SSH_BINARY", fake), true).unwrap(),
            Path::new(fake)
        );
        assert_eq!(
            external_tool_in(
                "git",
                &injected("MINICODE_GIT_BINARY", "/usr/bin/git"),
                true
            )
            .unwrap(),
            Path::new("/usr/bin/git")
        );
    }
}
