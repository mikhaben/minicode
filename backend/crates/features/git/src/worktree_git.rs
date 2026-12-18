use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio_util::sync::CancellationToken;

use super::error::GitServiceError;
use super::worktree_paths::{path_limit_error, volume_limits, worktree_root};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::path_limits::PathLimits;
use minicode_platform::process::command::{CommandError, CommandOutput};
use minicode_platform::process::git::{GIT_OUTPUT_BYTES, GitRunner, checked_text};
use minicode_sessions::ports::{SessionWorktrees, WorktreeEntry};

const LIST: &[&str] = &["worktree", "list", "--porcelain"];
const LIST_Z: &[&str] = &["worktree", "list", "--porcelain", "-z"];

const OLD_GIT_USAGE: i32 = 129;

const CREATE_BEFORE_ADD: &str = "worktrees.create.before_add";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostWorktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    pub is_main: bool,
    pub missing: bool,
    pub locked: bool,
    pub prunable: bool,
}

pub(crate) struct NewWorktree<'a> {
    pub branch: &'a str,
    pub base: &'a str,
    pub existing: bool,
    pub source: &'a Path,
}

fn parse(text: &str) -> Vec<HostWorktree> {
    let mut trees: Vec<HostWorktree> = Vec::new();
    for field in text.split('\0') {
        if let Some(path) = field.strip_prefix("worktree ") {
            trees.push(HostWorktree {
                path: PathBuf::from(path),
                branch: None,
                head: String::new(),
                is_main: trees.is_empty(),
                missing: false,
                locked: false,
                prunable: false,
            });
            continue;
        }
        let Some(tree) = trees.last_mut() else {
            continue;
        };
        if let Some(head) = field.strip_prefix("HEAD ") {
            head.clone_into(&mut tree.head);
        } else if let Some(branch) = field.strip_prefix("branch refs/heads/") {
            tree.branch = Some(branch.to_owned());
        } else if field == "locked" || field.starts_with("locked ") {
            tree.locked = true;
        } else if field == "prunable" || field.starts_with("prunable ") {
            tree.prunable = true;
        }
    }
    trees
}

async fn porcelain<F, Fut>(run: F) -> Result<String, GitServiceError>
where
    F: Fn(&'static [&'static str]) -> Fut,
    Fut: Future<Output = Result<CommandOutput, CommandError>>,
{
    let output = run(LIST_Z).await?;
    if output.code == Some(OLD_GIT_USAGE) {
        let listing = checked_text(run(LIST).await?, LIST, GIT_OUTPUT_BYTES)?;
        return Ok(listing.replace('\n', "\0"));
    }
    Ok(checked_text(output, LIST_Z, GIT_OUTPUT_BYTES)?)
}

pub(crate) async fn git_in(
    git: &GitRunner,
    cwd: &Path,
    args: &[&str],
    cancel: Option<&CancellationToken>,
) -> Result<String, GitServiceError> {
    let mut options = git.options();
    if let Some(cancel) = cancel {
        options.cancel = cancel.clone();
    }
    Ok(git.checked(cwd, args, options).await?)
}

async fn available(path: &Path) -> Result<Option<PathBuf>, GitServiceError> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) if metadata.is_dir() => tokio::fs::canonicalize(path)
            .await
            .map(Some)
            .map_err(|error| GitServiceError::io("realpath", path, error)),
        _ => Ok(None),
    }
}

pub(crate) async fn host_worktrees(
    git: &GitRunner,
    cwd: &Path,
    home: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<(Vec<HostWorktree>, Option<PathBuf>), GitServiceError> {
    let directory = tokio::fs::metadata(cwd).await;
    match directory {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(project_folder_missing(cwd)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(project_folder_missing(cwd));
        }
        Err(error) => return Err(GitServiceError::io("read project folder", cwd, error)),
    }
    let text = porcelain(move |args| {
        let mut options = git.options();
        options.cancel = cancel.clone();
        git.output(cwd, args, options)
    })
    .await?;
    let mut trees = parse(&text);
    for tree in &mut trees {
        match available(&tree.path).await? {
            Some(real) => tree.path = real,
            None => tree.missing = true,
        }
    }
    let Some(main) = trees.first() else {
        return Err(GitServiceError::Failed(
            "No working copies found".to_owned(),
        ));
    };
    let root = match home {
        Some(home) if !main.missing => Some(worktree_root(home, &main.path).await?),
        _ => None,
    };
    Ok((trees, root))
}

fn project_folder_missing(path: &Path) -> GitServiceError {
    GitServiceError::not_found(
        "project_folder_missing",
        format!("Project folder is missing: {}", path.display()),
    )
}

fn unavailable() -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        "Choose an available worktree of this project",
    )
    .with_reason("worktree_unavailable")
}

pub(crate) async fn resolve_host_worktree(
    git: &GitRunner,
    project_cwd: &Path,
    requested: Option<&str>,
    cancel: &CancellationToken,
) -> Result<PathBuf, BackendError> {
    let Some(requested) = requested.filter(|requested| {
        !requested.is_empty() && Path::new(requested).as_os_str() != project_cwd.as_os_str()
    }) else {
        return Ok(project_cwd.to_owned());
    };
    if requested.contains('\0') {
        return Err(
            BackendError::new(ErrorCode::BadRequest, "Invalid working copy")
                .with_reason("worktree_cwd_invalid"),
        );
    }
    let requested = Path::new(requested);
    if !requested.is_absolute() {
        return Err(unavailable());
    }
    let actual = available(requested)
        .await?
        .unwrap_or_else(|| requested.to_owned());
    if actual == project_cwd {
        return Ok(project_cwd.to_owned());
    }
    let (trees, _) = host_worktrees(git, project_cwd, None, cancel).await?;
    if trees
        .iter()
        .any(|tree| tree.path == actual && !tree.missing)
    {
        Ok(actual)
    } else {
        Err(unavailable())
    }
}

fn invalid_branch(message: impl Into<String>) -> GitServiceError {
    GitServiceError::refused("branch_name_invalid", message)
}

pub(crate) async fn check_branch(
    git: &GitRunner,
    cwd: &Path,
    branch: &str,
    cancel: &CancellationToken,
) -> Result<(), GitServiceError> {
    if branch.is_empty() || branch.starts_with('-') || branch.starts_with('@') {
        return Err(invalid_branch("Enter a valid branch name"));
    }
    match git_in(
        git,
        cwd,
        &["check-ref-format", "--branch", branch],
        Some(cancel),
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(GitServiceError::Failed(message)) => Err(invalid_branch(message)),
        Err(error) => Err(error),
    }
}

pub(crate) fn branch_slug(branch: &str) -> String {
    branch
        .chars()
        .map(|c| {
            if c.is_alphabetic() || c.is_numeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn undone(error: GitServiceError, cleanup: io::Result<()>, path: &Path) -> GitServiceError {
    match cleanup {
        Ok(()) => error,
        Err(cleanup) => GitServiceError::Incomplete {
            error: Box::new(error),
            cleanup: Box::new(GitServiceError::io("rmdir", path, cleanup)),
        },
    }
}

fn path_exists(path: &Path) -> GitServiceError {
    GitServiceError::conflict(
        "worktree_path_exists",
        format!(
            "{} already exists. Choose another branch name.",
            path.display()
        ),
    )
}

fn create_folder(
    path: &Path,
    shown: &Path,
    limits: PathLimits,
    all: bool,
) -> Result<(), GitServiceError> {
    let created = if all {
        std::fs::create_dir_all(path)
    } else {
        std::fs::create_dir(path)
    };
    created.map_err(|error| match error.kind() {
        io::ErrorKind::InvalidFilename => path_limit_error(shown, limits),
        io::ErrorKind::AlreadyExists if !all => path_exists(path),
        _ => GitServiceError::io("mkdir", path, error),
    })
}

pub(crate) async fn create_host_worktree(
    git: &GitRunner,
    cwd: &Path,
    new: NewWorktree<'_>,
    home: &Path,
    cancel: &CancellationToken,
    admit: &(dyn Fn() -> Result<(), BackendError> + Sync),
) -> Result<HostWorktree, GitServiceError> {
    let NewWorktree {
        branch,
        base,
        existing,
        source,
    } = new;
    let inside = git_in(
        git,
        cwd,
        &["rev-parse", "--is-inside-work-tree"],
        Some(cancel),
    )
    .await;
    if !matches!(inside.as_deref().map(str::trim), Ok("true")) {
        return Err(worktree_needs_checkout(cwd));
    }
    check_branch(git, cwd, branch, cancel).await?;
    let (trees, root) = host_worktrees(git, cwd, Some(home), cancel).await?;
    let Some(root) = root else {
        return Err(home_missing());
    };
    if trees
        .iter()
        .any(|tree| tree.branch.as_deref() == Some(branch))
    {
        return Err(GitServiceError::conflict(
            "branch_has_worktree",
            "This branch already has a working copy. Select it from the picker.",
        ));
    }
    let named = format!("refs/heads/{branch}");
    if !existing
        && git_in(
            git,
            cwd,
            &["rev-parse", "--verify", "--quiet", &named],
            Some(cancel),
        )
        .await
        .is_ok()
    {
        return Err(GitServiceError::conflict(
            "branch_exists",
            format!("Branch {branch} already exists"),
        ));
    }
    let path = root.join(branch_slug(branch));
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Err(path_exists(&path));
    }
    let from = if existing {
        format!("refs/heads/{branch}")
    } else {
        base.to_owned()
    };
    let resolved = git_in(
        git,
        source,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{from}^{{commit}}"),
        ],
        Some(cancel),
    )
    .await;
    let commit = match resolved {
        Ok(commit) => commit.trim().to_owned(),
        Err(GitServiceError::Failed(message)) => {
            return Err(GitServiceError::refused("worktree_base_invalid", message));
        }
        Err(error) => return Err(error),
    };
    let root_existed = tokio::fs::try_exists(&root).await.unwrap_or(false);
    let limits = volume_limits(&root).await?;
    admit()?;
    blocking({
        let (root, path) = (root.clone(), path.clone());
        move || create_folder(&root, &path, limits, true)
    })
    .await?;
    if let Err(error) = admit() {
        let cleanup = if root_existed {
            Ok(())
        } else {
            tokio::fs::remove_dir(&root).await
        };
        return Err(undone(error.into(), cleanup, &root));
    }
    blocking({
        let path = path.clone();
        move || create_folder(&path, &path, limits, false)
    })
    .await?;
    let shown = path.to_string_lossy().into_owned();
    let added = match admit() {
        Err(error) => Err(error.into()),
        Ok(()) => {
            if testing::pause_armed(CREATE_BEFORE_ADD) {
                let held = tokio::task::spawn_blocking(|| testing::pause(CREATE_BEFORE_ADD)).await;
                if let Err(error) = held {
                    tracing::warn!(
                        error_kind = if error.is_panic() {
                            "join.panic"
                        } else {
                            "join.cancelled"
                        },
                        event = "worktrees.create",
                        "a test pause failed: {error}"
                    );
                }
            }
            if existing {
                git_in(git, cwd, &["worktree", "add", "--", &shown, branch], None).await
            } else {
                git_in(
                    git,
                    cwd,
                    &[
                        "worktree",
                        "add",
                        "--no-track",
                        "-b",
                        branch,
                        "--",
                        &shown,
                        &commit,
                    ],
                    None,
                )
                .await
            }
        }
    };
    if let Err(error) = added {
        let cleanup = tokio::fs::remove_dir(&path).await;
        return Err(undone(error, cleanup, &path));
    }
    let created = async {
        let real = tokio::fs::canonicalize(&path)
            .await
            .map_err(|error| GitServiceError::io("realpath", &path, error))?;
        let (trees, _) = host_worktrees(git, cwd, Some(home), cancel).await?;
        Ok::<_, GitServiceError>(trees.into_iter().find(|tree| tree.path == real))
    }
    .await;
    match created {
        Ok(Some(tree)) => Ok(tree),
        Ok(None) => Err(GitServiceError::Failed(format!(
            "Worktree created at {shown}, branch {branch}, but could not be found. Refresh the \
             picker."
        ))),
        Err(error) => Err(GitServiceError::Failed(format!(
            "{error}; worktree created at {shown}, branch {branch}; inspect before retrying"
        ))),
    }
}

pub(crate) fn automatic_branch(branch: &str) -> bool {
    branch.starts_with("mc/")
}

pub async fn rename_host_worktree_branch<F, Fut>(
    git: &GitRunner,
    cwd: &Path,
    path: &Path,
    expected: &str,
    branch: &str,
    cancel: &CancellationToken,
    final_check: F,
) -> Result<HostWorktree, GitServiceError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Box<dyn Send>, BackendError>>,
{
    if !automatic_branch(expected) {
        return Err(GitServiceError::refused(
            "worktree_branch_not_automatic",
            "Choose an automatically created worktree branch",
        ));
    }
    check_branch(git, cwd, branch, cancel).await?;
    let (trees, _) = host_worktrees(git, cwd, None, cancel).await?;
    let Some(tree) = trees
        .into_iter()
        .find(|tree| tree.path == path && !tree.missing)
        .filter(|tree| !tree.is_main && tree.branch.as_deref() == Some(expected))
    else {
        return Err(GitServiceError::conflict(
            "worktree_branch_changed",
            "The worktree branch has changed",
        ));
    };
    if branch == expected {
        return Ok(tree);
    }
    let _path_use = final_check().await?;
    git_in(git, &tree.path, &["branch", "-m", expected, branch], None).await?;
    let (trees, _) = host_worktrees(git, cwd, None, &CancellationToken::new()).await?;
    trees
        .into_iter()
        .find(|renamed| renamed.path == tree.path)
        .ok_or_else(|| {
            GitServiceError::Failed(
                "Branch renamed, but its worktree could not be found".to_owned(),
            )
        })
}

pub(crate) fn home_missing() -> GitServiceError {
    GitServiceError::Backend(
        BackendError::new(
            ErrorCode::Unavailable,
            "Cannot find the home folder or resolve the main checkout for ~/.minicode/worktrees",
        )
        .with_reason("home_missing"),
    )
}

const WORKTREE_INCLUDE: &str = ".worktreeinclude";

pub async fn generated_branch_name(
    git: &GitRunner,
    cwd: &Path,
    desired: &str,
) -> Result<String, BackendError> {
    check_branch(git, cwd, desired, &CancellationToken::new()).await?;
    let refs = git_in(
        git,
        cwd,
        &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads"],
        None,
    )
    .await?;
    let refs: std::collections::HashSet<_> = refs.lines().collect();
    let parts: Vec<_> = desired.split('/').collect();
    for end in 1..parts.len() {
        if refs.contains(parts[..end].join("/").as_str()) {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "A branch occupies the naming prefix; choose another prefix",
            )
            .with_reason("branch_namespace_conflict"));
        }
    }
    for suffix in 0..=refs.len() {
        let candidate = if suffix == 0 {
            desired.to_owned()
        } else {
            format!("{desired}-{suffix}")
        };
        if !refs.contains(candidate.as_str())
            && !refs
                .iter()
                .any(|name| name.starts_with(&format!("{candidate}/")))
        {
            return Ok(candidate);
        }
    }
    Err(BackendError::new(
        ErrorCode::Conflict,
        "No available branch name; temporary branch kept",
    ))
}

pub(crate) struct Included {
    top: PathBuf,
    files: Vec<String>,
}

fn worktree_needs_checkout(path: &Path) -> GitServiceError {
    GitServiceError::refused(
        "not_a_repository",
        format!(
            "{} is not a Git checkout. Choose the folder of the Git project to create its worktree.",
            path.display()
        ),
    )
}

pub(crate) async fn included(
    git: &GitRunner,
    source: &Path,
    cancel: &CancellationToken,
) -> Result<Included, GitServiceError> {
    let top = git_in(git, source, &["rev-parse", "--show-toplevel"], Some(cancel))
        .await
        .map_err(|error| match error {
            GitServiceError::Failed(_) => worktree_needs_checkout(source),
            other => other,
        })?;
    let top = PathBuf::from(top.trim_end_matches('\n'));
    let include = top.join(WORKTREE_INCLUDE);
    match tokio::fs::symlink_metadata(&include).await {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Included {
                top,
                files: Vec::new(),
            });
        }
        Err(error) => return Err(GitServiceError::io("stat", include, error)),
    }
    let from = format!("--exclude-from={}", include.display());
    let named = git_in(
        git,
        &top,
        &["ls-files", "--others", "--ignored", "-z", from.as_str()],
        Some(cancel),
    )
    .await
    .map_err(|error| match error {
        GitServiceError::Limit { limit, .. } => GitServiceError::Limit {
            limit,
            sentence: format!(
                "The files {WORKTREE_INCLUDE} names are too many to copy into a new worktree; \
                 name fewer in it."
            ),
        },
        other => other,
    })?;
    let named: Vec<String> = named
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();
    if named.is_empty() {
        return Ok(Included { top, files: named });
    }
    let mut options = git.options();
    options.cancel = cancel.clone();
    options.input = Some(named.join("\0").into_bytes());
    let args = ["check-ignore", "--stdin", "-z"];
    let output = git.output(&top, &args, options).await?;
    let ignored = match output.code {
        Some(1) if !output.truncated => String::new(),
        _ => checked_text(output, &args, git.options().max_bytes)?,
    };
    let ignored: std::collections::HashSet<&str> = ignored
        .split('\0')
        .filter(|path| !path.is_empty())
        .collect();
    let files = named
        .iter()
        .filter(|path| ignored.contains(path.as_str()))
        .cloned()
        .collect();
    Ok(Included { top, files })
}

pub(crate) async fn seed_included(
    included: Included,
    target: &Path,
) -> Result<usize, GitServiceError> {
    let Included { top, files } = included;
    let target = target.to_owned();
    blocking(move || {
        let mut copied = 0;
        for relative in &files {
            let (from, to) = (top.join(relative), target.join(relative));
            if std::fs::symlink_metadata(&to).is_ok() {
                continue;
            }
            let components: Vec<_> = Path::new(relative).components().collect();
            let mut folder = target.clone();
            for component in &components[..components.len().saturating_sub(1)] {
                folder.push(component);
                match std::fs::symlink_metadata(&folder) {
                    Ok(meta) if meta.is_dir() => {}
                    Ok(_) => {
                        return Err(GitServiceError::refused(
                            "worktree_include_outside",
                            format!(
                                "{} in the new worktree isn't a folder, so {relative} from \
                                 {WORKTREE_INCLUDE} isn't copied through it",
                                folder.display()
                            ),
                        ));
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        std::fs::create_dir(&folder)
                            .map_err(|error| GitServiceError::io("mkdir", &folder, error))?;
                    }
                    Err(error) => return Err(GitServiceError::io("stat", &folder, error)),
                }
            }
            let kind = std::fs::symlink_metadata(&from)
                .map_err(|error| GitServiceError::io("stat", &from, error))?;
            if kind.file_type().is_symlink() {
                let link = std::fs::read_link(&from)
                    .map_err(|error| GitServiceError::io("readlink", &from, error))?;
                std::os::unix::fs::symlink(link, &to)
                    .map_err(|error| GitServiceError::io("symlink", &to, error))?;
            } else {
                let mut source = std::fs::File::open(&from)
                    .map_err(|error| GitServiceError::io("open", &from, error))?;
                let mut copy = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&to)
                    .map_err(|error| GitServiceError::io("create", &to, error))?;
                io::copy(&mut source, &mut copy)
                    .map_err(|error| GitServiceError::io("copy", &to, error))?;
                copy.set_permissions(kind.permissions())
                    .map_err(|error| GitServiceError::io("chmod", &to, error))?;
            }
            copied += 1;
        }
        Ok(copied)
    })
    .await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, GitServiceError> + Send + 'static,
) -> Result<T, GitServiceError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| GitServiceError::Failed(format!("a folder operation failed: {error}")))?
}

pub struct GitWorktrees(pub GitRunner);

impl SessionWorktrees for GitWorktrees {
    fn resolve<'a>(
        &'a self,
        project: &'a Path,
        requested: Option<&'a str>,
    ) -> BoxFuture<'a, Result<PathBuf, BackendError>> {
        async move {
            resolve_host_worktree(&self.0, project, requested, &CancellationToken::new()).await
        }
        .boxed()
    }

    fn list<'a>(
        &'a self,
        project: &'a Path,
    ) -> BoxFuture<'a, Result<Vec<WorktreeEntry>, BackendError>> {
        async move {
            let (trees, _) =
                host_worktrees(&self.0, project, None, &CancellationToken::new()).await?;
            Ok(trees
                .into_iter()
                .map(|tree| WorktreeEntry {
                    path: tree.path,
                    branch: tree.branch,
                    missing: tree.missing,
                })
                .collect())
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn output(code: i32, stdout: &str) -> CommandOutput {
        CommandOutput {
            stdout: stdout.as_bytes().to_vec(),
            stderr: if code == 0 {
                String::new()
            } else {
                "usage: git worktree list".to_owned()
            },
            code: Some(code),
            truncated: false,
            stdout_bytes: stdout.len() as u64,
        }
    }

    #[test]
    fn porcelain_records_keep_newline_paths_and_flags() {
        let text = "worktree /repo\0HEAD aaa\0branch refs/heads/main\0\0\
                    worktree /odd/quote\"\nline\0HEAD bbb\0branch refs/heads/odd\0locked\0\0\
                    worktree /gone\0HEAD ccc\0detached\0locked moved away\0prunable gitdir file \
                    points to non-existent location\0\0";
        let trees = parse(text);
        assert_eq!(trees.len(), 3, "{trees:#?}");
        assert_eq!(
            trees[0],
            HostWorktree {
                path: PathBuf::from("/repo"),
                branch: Some("main".to_owned()),
                head: "aaa".to_owned(),
                is_main: true,
                missing: false,
                locked: false,
                prunable: false,
            }
        );
        assert_eq!(trees[1].path, Path::new("/odd/quote\"\nline"));
        assert!(trees[1].locked && !trees[1].is_main && !trees[1].prunable);
        assert_eq!(trees[2].branch, None);
        assert!(trees[2].locked && trees[2].prunable);
    }

    #[tokio::test]
    async fn old_git_falls_back_to_the_line_listing_only_on_its_usage_exit() {
        let asked = Mutex::new(Vec::new());
        let text = porcelain(|args| {
            asked.lock().unwrap().push(args.len());
            let answer = if args.contains(&"-z") {
                output(129, "")
            } else {
                output(
                    0,
                    "worktree /repo\nHEAD aaa\nbranch refs/heads/main\n\n\
                     worktree /repo/linked\nHEAD bbb\nbranch refs/heads/feature\n\n",
                )
            };
            async move { Ok(answer) }
        })
        .await
        .unwrap();
        assert_eq!(*asked.lock().unwrap(), [4, 3]);
        let trees = parse(&text);
        assert_eq!(
            trees
                .iter()
                .map(|tree| (tree.path.clone(), tree.branch.clone()))
                .collect::<Vec<_>>(),
            [
                (PathBuf::from("/repo"), Some("main".to_owned())),
                (PathBuf::from("/repo/linked"), Some("feature".to_owned())),
            ]
        );

        let asked = Mutex::new(0);
        let failed = porcelain(|_| {
            *asked.lock().unwrap() += 1;
            async { Ok(output(128, "")) }
        })
        .await;
        assert!(
            matches!(failed, Err(GitServiceError::Failed(_))),
            "{failed:?}"
        );
        assert_eq!(*asked.lock().unwrap(), 1);
    }

    #[test]
    fn slugs_keep_letters_and_numbers_of_every_script() {
        assert_eq!(branch_slug("feature/task"), "feature-task");
        assert_eq!(branch_slug("фича/é_1-2"), "фича-é_1-2");
        assert_eq!(branch_slug("v2.0/..x"), "v2-0---x");
        assert_eq!(branch_slug("Ⅻ½٣"), "Ⅻ½٣");
        assert_eq!(branch_slug("a b+c"), "a-b-c");
    }
}
