use std::cmp::Ordering;
use std::collections::HashMap;
use std::io;
use std::panic;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::api::{SessionEvent, SessionEvents};
use super::errors::SessionError;
use super::store::SessionStore;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{LimitExceeded, testing};
use minicode_platform::store::Store;
use minicode_protocol::history::{DirectoryEntry, HostDirectory};
use minicode_protocol::sessions::HostProject;
use tracing::Instrument;

const BROWSE_PATH_CHARS: u64 = 4096;
const BROWSE_ENTRIES: usize = 500;

const MASCOT_BYTES: usize = 32;

pub(crate) async fn open(
    store: &Store,
    events: &SessionEvents,
    cwd: &str,
) -> Result<HostProject, SessionError> {
    let real = real_dir(cwd).await?;
    let name = folder_name(&real);
    let (store, events) = (store.clone(), events.clone());
    let task = tokio::spawn(
        async move {
            let (project, inserted) = SessionStore::write(&store, move |tx| {
                SessionStore::register_project(tx, &real, &name)
            })
            .await?;
            if inserted {
                events.publish(SessionEvent::ProjectRegistered {
                    project_id: project.id.clone(),
                });
            }
            Ok(project)
        }
        .in_current_span(),
    );
    match task.await {
        Ok(result) => result,
        Err(error) if error.is_panic() => panic::resume_unwind(error.into_panic()),
        Err(_) => Err(SessionError::Stopping),
    }
}

pub fn is_mascot_id(mascot: &str) -> bool {
    (1..=MASCOT_BYTES).contains(&mascot.len())
        && mascot
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub(crate) async fn real_dir(cwd: &str) -> Result<PathBuf, SessionError> {
    if cwd.contains('\0') || !Path::new(cwd).is_absolute() {
        return Err(SessionError::PathNotAbsolute(cwd.to_owned()));
    }
    let real = tokio::fs::canonicalize(cwd)
        .await
        .map_err(|error| unusable(cwd, &error))?;
    let metadata = tokio::fs::metadata(&real)
        .await
        .map_err(|error| unusable(cwd, &error))?;
    if !metadata.is_dir() {
        return Err(SessionError::NotADirectory(cwd.to_owned()));
    }
    Ok(real)
}

fn folder_name(real: &Path) -> String {
    real.file_name()
        .unwrap_or(real.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn unusable(cwd: &str, error: &io::Error) -> SessionError {
    match error.kind() {
        io::ErrorKind::NotFound => SessionError::PathNotFound(cwd.to_owned()),
        io::ErrorKind::NotADirectory => SessionError::NotADirectory(cwd.to_owned()),
        _ => SessionError::UnusablePath {
            path: cwd.to_owned(),
            message: error.to_string(),
        },
    }
}

pub(crate) async fn browse(path: Option<String>) -> Result<HostDirectory, SessionError> {
    if let Some(path) = &path {
        let chars = path.chars().count() as u64;
        if chars > BROWSE_PATH_CHARS {
            return Err(SessionError::Limit {
                sentence: "The path is too long.".to_owned(),
                limit: LimitExceeded {
                    name: "browse_path_chars",
                    limit: BROWSE_PATH_CHARS,
                    actual: chars,
                },
            });
        }
        if path.contains('\0') {
            return Err(SessionError::PathInvalid(path.clone()));
        }
    }
    let requested = match path.filter(|path| !path.trim().is_empty()) {
        Some(path) => PathBuf::from(path),
        None => testing::user_home()
            .map_err(BackendError::from)?
            .ok_or_else(|| {
                SessionError::Wire(BackendError::new(
                    ErrorCode::Unavailable,
                    "this machine names no home folder",
                ))
            })?,
    };
    if !requested.is_absolute() {
        return Err(SessionError::PathNotAbsolute(
            requested.display().to_string(),
        ));
    }
    let path = resolve(&requested);
    tokio::task::spawn_blocking(move || list_folders(&path))
        .await
        .map_err(|error| {
            SessionError::Wire(BackendError::new(
                ErrorCode::Internal,
                format!("the folder listing stopped: {error}"),
            ))
        })?
}

fn list_folders(path: &Path) -> Result<HostDirectory, SessionError> {
    let shown = path.display().to_string();
    let metadata = std::fs::metadata(path).map_err(|error| unusable(&shown, &error))?;
    if !metadata.is_dir() {
        return Err(SessionError::NotADirectory(shown));
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|error| unusable(&shown, &error))? {
        let entry = entry.map_err(|error| unusable(&shown, &error))?;
        let is_dir = entry
            .file_type()
            .map_err(|error| unusable(&shown, &error))?
            .is_dir();
        if let (true, Ok(name)) = (is_dir, entry.file_name().into_string()) {
            names.push(name);
        }
    }
    names.sort_by(|a, b| by_name(a, b));
    let truncated = names.len() > BROWSE_ENTRIES;
    let entries = names
        .into_iter()
        .take(BROWSE_ENTRIES)
        .map(|name| DirectoryEntry {
            path: path.join(&name).display().to_string(),
            name,
        })
        .collect();
    Ok(HostDirectory {
        path: shown,
        parent: path.parent().map(|parent| parent.display().to_string()),
        entries,
        truncated,
    })
}

fn by_name(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

fn resolve(path: &Path) -> PathBuf {
    let mut resolved = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::Normal(name) => resolved.push(name),
            Component::ParentDir => {
                resolved.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    resolved
}

#[derive(Debug, Default)]
pub(crate) struct Switches(Mutex<SwitchState>);

#[derive(Debug, Default)]
struct SwitchState {
    switching: Vec<CheckoutHold>,
    running: HashMap<String, Claim>,
}

#[derive(Debug)]
struct Claim {
    folder: PathBuf,
    title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutHold {
    pub folder: PathBuf,
    pub nested: Vec<PathBuf>,
}

impl CheckoutHold {
    fn holds(&self, folder: &Path) -> bool {
        folder.starts_with(&self.folder) && !self.nested.iter().any(|tree| folder.starts_with(tree))
    }
}

impl Switches {
    fn lock(&self) -> MutexGuard<'_, SwitchState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn begin(
        self: &Arc<Self>,
        hold: CheckoutHold,
    ) -> Result<BranchSwitchGuard, SessionError> {
        let mut state = self.lock();
        if state
            .switching
            .iter()
            .any(|held| held.folder == hold.folder)
        {
            return Err(SessionError::BranchSwitchInProgress);
        }
        let mut holders: Vec<String> = state
            .running
            .values()
            .filter(|claim| hold.holds(&claim.folder))
            .map(|claim| claim.title.clone())
            .collect();
        if !holders.is_empty() {
            holders.sort();
            return Err(SessionError::SessionsRunning(holders));
        }
        state.switching.push(hold.clone());
        Ok(BranchSwitchGuard {
            switches: Arc::clone(self),
            hold,
        })
    }

    pub(crate) fn is_switching(&self, folder: &Path) -> bool {
        self.lock().switching.iter().any(|held| held.holds(folder))
    }

    pub(crate) fn claim(
        &self,
        folder: &Path,
        session_id: &str,
        title: &str,
    ) -> Result<(), SessionError> {
        let mut state = self.lock();
        if state.switching.iter().any(|held| held.holds(folder)) {
            return Err(SessionError::BranchSwitchInProgress);
        }
        state.running.insert(
            session_id.to_owned(),
            Claim {
                folder: folder.to_owned(),
                title: title.to_owned(),
            },
        );
        Ok(())
    }

    pub(crate) fn retain(&self, running: impl Fn(&str) -> Option<String>) {
        self.lock()
            .running
            .retain(|session_id, claim| match running(session_id) {
                Some(title) => {
                    claim.title = title;
                    true
                }
                None => false,
            });
    }
}

#[must_use = "the switch ends when the guard drops"]
#[derive(Debug)]
pub struct BranchSwitchGuard {
    switches: Arc<Switches>,
    hold: CheckoutHold,
}

impl Drop for BranchSwitchGuard {
    fn drop(&mut self) {
        let mut state = self.switches.lock();
        if let Some(index) = state.switching.iter().position(|held| *held == self.hold) {
            state.switching.remove(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkout(folder: &str, nested: &[&str]) -> CheckoutHold {
        CheckoutHold {
            folder: PathBuf::from(folder),
            nested: nested.iter().map(PathBuf::from).collect(),
        }
    }

    #[test]
    fn a_switch_and_a_turn_exclude_each_other_per_checkout() {
        let switches = Arc::new(Switches::default());
        let guard = switches.begin(checkout("/repo", &[])).unwrap();
        assert!(matches!(
            switches.begin(checkout("/repo", &[])),
            Err(SessionError::BranchSwitchInProgress)
        ));
        assert!(matches!(
            switches.claim(Path::new("/repo/app"), "s", "Fix the theme"),
            Err(SessionError::BranchSwitchInProgress)
        ));
        assert!(switches.is_switching(Path::new("/repo")));
        switches
            .claim(Path::new("/other"), "t", "Elsewhere")
            .unwrap();
        drop(guard);
        assert!(!switches.is_switching(Path::new("/repo")));
        switches
            .claim(Path::new("/repo/app"), "s", "Fix the theme")
            .unwrap();
        assert!(matches!(
            switches.begin(checkout("/repo", &[])),
            Err(SessionError::SessionsRunning(_))
        ));
        drop(switches.begin(checkout("/other-repo", &[])).unwrap());
        switches.retain(|session| (session != "s").then(|| "Elsewhere".to_owned()));
        drop(switches.begin(checkout("/repo", &[])).unwrap());
    }

    #[test]
    fn sessions_in_other_worktrees_never_hold_a_checkout() {
        let switches = Arc::new(Switches::default());
        switches
            .claim(Path::new("/worktrees/feature"), "sibling", "Sibling")
            .unwrap();
        switches
            .claim(Path::new("/repo/.worktrees/nested/app"), "nested", "Nested")
            .unwrap();
        let main = switches
            .begin(checkout("/repo", &["/repo/.worktrees/nested"]))
            .unwrap();
        switches
            .claim(Path::new("/repo/.worktrees/nested"), "later", "Later")
            .unwrap();
        assert!(!switches.is_switching(Path::new("/worktrees/feature")));
        assert!(matches!(
            switches.claim(Path::new("/repo"), "main", "Main"),
            Err(SessionError::BranchSwitchInProgress)
        ));
        drop(main);
        assert!(matches!(
            switches.begin(checkout("/repo/.worktrees/nested", &[])),
            Err(SessionError::SessionsRunning(_))
        ));
    }

    #[test]
    fn a_refusal_names_the_sessions_running_in_the_checkout() {
        let switches = Arc::new(Switches::default());
        switches
            .claim(Path::new("/repo"), "s", "Fix the theme")
            .unwrap();
        let one = switches.begin(checkout("/repo", &[])).unwrap_err();
        assert_eq!(
            one.to_string(),
            "“Fix the theme” is running a turn in this checkout; stop it or wait for it first"
        );
        switches
            .claim(Path::new("/repo/app"), "t", "Add a chart")
            .unwrap();
        switches
            .claim(Path::new("/elsewhere"), "u", "Not here")
            .unwrap();
        switches.retain(|session| {
            Some(
                if session == "s" {
                    "Theme fixes"
                } else {
                    "Add a chart"
                }
                .to_owned(),
            )
        });
        let two = switches.begin(checkout("/repo", &[])).unwrap_err();
        assert_eq!(
            two.to_string(),
            "“Add a chart” and “Theme fixes” are running turns in this checkout; stop them or \
             wait for them first"
        );
    }

    #[test]
    fn folders_sort_ignoring_case_then_by_bytes() {
        let mut names = ["b", "A", "a", "B", "_x", "1", "Zulu"];
        names.sort_by(|a, b| by_name(a, b));
        assert_eq!(names, ["1", "_x", "A", "a", "B", "b", "Zulu"]);
    }

    #[test]
    fn browse_paths_resolve_by_name() {
        for (path, resolved) in [
            ("/a/b/../c/./d/", "/a/c/d"),
            ("//a//b", "/a/b"),
            ("/..", "/"),
            ("/a/../..", "/"),
        ] {
            assert_eq!(resolve(Path::new(path)), Path::new(resolved), "{path}");
        }
    }
}

#[cfg(test)]
mod home_guard_tests {
    use super::*;

    const PROBE: &str = "MINICODE_HOME_GUARD_PROBE";

    #[test]
    fn browsing_a_home_outside_the_test_root_fails_in_test_mode() {
        if std::env::var_os(PROBE).is_none() {
            let temp = tempfile::tempdir().unwrap();
            let (root, home) = (temp.path().join("root"), temp.path().join("home"));
            std::fs::create_dir(&root).unwrap();
            std::fs::create_dir(&home).unwrap();
            let (_, module) = module_path!().split_once("::").unwrap();
            let test =
                format!("{module}::browsing_a_home_outside_the_test_root_fails_in_test_mode");
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([test.as_str(), "--exact"])
                .env_clear()
                .env("HOME", &home)
                .env("MINICODE_TEST", "1")
                .env("MINICODE_TEST_ROOT", &root)
                .env(PROBE, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "the rooted run failed\n{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let error = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(browse(None))
            .unwrap_err();
        match error {
            SessionError::Wire(error) => {
                assert_eq!(
                    (error.code, error.reason.as_deref()),
                    (ErrorCode::Internal, Some("test_isolation"))
                );
                assert!(
                    error.message.contains("is outside the test root"),
                    "{}",
                    error.message
                );
            }
            other => panic!("expected the isolation refusal, got {other:?}"),
        }
    }
}
