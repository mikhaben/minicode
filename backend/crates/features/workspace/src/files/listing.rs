use std::cmp::Ordering;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::ops::ControlFlow;
use std::path::Path;

use tokio_util::sync::CancellationToken;

use super::MAX_PROJECT_FILES;
use crate::error::FilesError;
use minicode_kernel::testing;
use minicode_platform::HostOs;
use minicode_platform::process::command::CommandError;
use minicode_platform::user_files::{name_bytes, owned_name};

pub(crate) const WALK_ENTRY: &str = "files.walk.entry";

pub(crate) const WALK_DONE: &str = "files.walk.done";

const MAX_WALK_DIRS: usize = 4_000;

pub(super) const MAX_LIST_BYTES: usize = 8 * 1024 * 1024;

const SKIPPED: [&str; 28] = [
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".output",
    ".cache",
    ".turbo",
    ".parcel-cache",
    ".vercel",
    ".svelte-kit",
    "coverage",
    "__pycache__",
    ".venv",
    "venv",
    ".tox",
    ".mypy_cache",
    ".pytest_cache",
    ".gradle",
    ".idea",
    "Pods",
    "vendor",
    "bower_components",
    ".yarn",
    ".pnpm-store",
];

fn skipped(name: &[u8]) -> bool {
    SKIPPED.iter().any(|skipped| skipped.as_bytes() == name)
}

pub(crate) fn compare_natural_names(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (start_a, start_b) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let number_a = trim_zeros(&a[start_a..i]);
            let number_b = trim_zeros(&b[start_b..j]);
            let order = number_a
                .len()
                .cmp(&number_b.len())
                .then_with(|| number_a.cmp(number_b));
            if order != Ordering::Equal {
                return order;
            }
        } else {
            let order = a[i].to_ascii_lowercase().cmp(&b[j].to_ascii_lowercase());
            i += 1;
            j += 1;
            if order != Ordering::Equal {
                return order;
            }
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| a.cmp(b))
}

fn trim_zeros(digits: &[u8]) -> &[u8] {
    let start = digits
        .iter()
        .position(|digit| *digit != b'0')
        .unwrap_or(digits.len());
    &digits[start..]
}

pub(super) struct IgnoreNames {
    exact: HashSet<String>,
    suffixes: Vec<String>,
}

impl IgnoreNames {
    pub(super) fn near(start: &Path) -> IgnoreNames {
        let mut root = start;
        loop {
            if root.join(".git").symlink_metadata().is_ok()
                || root.join(".gitignore").symlink_metadata().is_ok()
            {
                break;
            }
            match root.parent() {
                Some(parent) => root = parent,
                None => {
                    root = start;
                    break;
                }
            }
        }
        let text = std::fs::read(root.join(".gitignore")).unwrap_or_default();
        IgnoreNames::parse(&String::from_utf8_lossy(&text))
    }

    fn parse(text: &str) -> IgnoreNames {
        let mut exact = HashSet::from([".git".to_owned()]);
        let mut suffixes = Vec::new();
        for raw in text.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw).trim();
            let line = line.trim_end_matches('/');
            if line.is_empty() || line.starts_with(['#', '!']) || line.contains('/') {
                continue;
            }
            match line.strip_prefix('*') {
                Some(suffix) if line.starts_with("*.") => {
                    if suffix.len() > 1 && !suffix.contains('*') {
                        suffixes.push(suffix.to_owned());
                    }
                }
                _ => {
                    exact.insert(line.to_owned());
                }
            }
        }
        IgnoreNames { exact, suffixes }
    }

    pub(super) fn matches(&self, name: &OsStr) -> bool {
        let name = name.to_string_lossy();
        self.exact.contains(&*name) || self.suffixes.iter().any(|suffix| name.ends_with(suffix))
    }
}

pub(super) struct Entry {
    pub name: OsString,
    pub is_dir: bool,
}

pub(super) fn read_entries(root: &Path) -> Result<Vec<Entry>, FilesError> {
    let io = |source| FilesError::io("list", root, source);
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(root).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name();
        if name == ".DS_Store" {
            continue;
        }
        let kind = entry.file_type().map_err(io)?;
        let is_dir = kind.is_dir()
            || (kind.is_symlink()
                && std::fs::metadata(entry.path()).is_ok_and(|meta| meta.is_dir()));
        entries.push(Entry { name, is_dir });
    }
    Ok(entries)
}

pub(super) fn nul_joined<'a>(names: impl Iterator<Item = &'a OsString>) -> Vec<u8> {
    let mut input = Vec::new();
    for name in names {
        input.extend_from_slice(name_bytes(name));
        input.push(0);
    }
    input
}

pub(super) fn nul_split(output: &[u8]) -> HashSet<OsString> {
    output
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| owned_name(name.to_vec()))
        .collect()
}

fn private_dir(path: &Path, home: &Path, os: HostOs) -> bool {
    name_bytes(path.as_os_str()).ends_with(b".app")
        || (os == HostOs::MacOs
            && (path == home.join("Library")
                || path == home.join(".Trash")
                || path == Path::new("/Library")
                || path == Path::new("/System")))
}

pub(crate) fn indexable_root(root: &Path, home: &Path, os: HostOs) -> bool {
    root.parent().is_some()
        && !private_dir(root, home, os)
        && root != home
        && !["/Users", "/Applications", "/Volumes", "/home"]
            .iter()
            .any(|system| root == Path::new(system))
}

fn listed(path: &[u8]) -> bool {
    let name = path.rsplit(|byte| *byte == b'/').next().unwrap_or(path);
    !(path.is_empty()
        || path.ends_with(b"/")
        || path.split(|byte| *byte == b'/').any(skipped)
        || name == b".DS_Store")
}

#[derive(Default)]
pub(super) struct ListingCount {
    pending: Vec<u8>,
    kept: usize,
}

impl ListingCount {
    pub(super) fn push(&mut self, chunk: &[u8]) -> ControlFlow<()> {
        for part in chunk.split_inclusive(|byte| *byte == 0) {
            let Some((&0, path)) = part.split_last() else {
                self.pending.extend_from_slice(part);
                continue;
            };
            self.pending.extend_from_slice(path);
            if listed(&self.pending) {
                self.kept += 1;
            }
            self.pending.clear();
            if self.kept > MAX_PROJECT_FILES {
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }
}

pub(super) fn project_files(stdout: &[u8], complete: bool) -> (Vec<String>, bool) {
    let stdout = if complete {
        stdout
    } else {
        stdout
            .iter()
            .rposition(|byte| *byte == 0)
            .map_or(&[][..], |end| &stdout[..end])
    };
    let mut files = Vec::new();
    let mut truncated = !complete;
    for path in stdout.split(|byte| *byte == 0).filter(|path| listed(path)) {
        if files.len() == MAX_PROJECT_FILES {
            truncated = true;
            break;
        }
        files.push(String::from_utf8_lossy(path).into_owned());
    }
    (files, truncated)
}

pub(super) fn walk(
    root: &Path,
    home: &Path,
    os: HostOs,
    cancel: &CancellationToken,
) -> Result<(Vec<String>, bool), FilesError> {
    let walked = walk_from(root, home, os, cancel);
    testing::pause(WALK_DONE);
    walked
}

fn walk_from(
    root: &Path,
    home: &Path,
    os: HostOs,
    cancel: &CancellationToken,
) -> Result<(Vec<String>, bool), FilesError> {
    let cancelled = || FilesError::Command(CommandError::Cancelled);
    let ignored = IgnoreNames::near(root);
    let mut dirs = vec![root.to_owned()];
    let mut files = Vec::new();
    let mut visited = 0;
    while !dirs.is_empty() && visited < MAX_WALK_DIRS && files.len() < MAX_PROJECT_FILES {
        visited += 1;
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let Some(dir) = dirs.pop() else { break };
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let entries: Vec<_> = read.filter_map(Result::ok).collect();
        for (index, entry) in entries.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            testing::pause_each(WALK_ENTRY);
            let name = entry.file_name();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if name == ".DS_Store" || kind.is_symlink() || ignored.matches(&name) {
                continue;
            }
            let path = dir.join(&name);
            if kind.is_dir() {
                if !skipped(name_bytes(&name)) && !private_dir(&path, home, os) {
                    dirs.push(path);
                }
                continue;
            }
            let relative = path.strip_prefix(root).unwrap_or(&path);
            files.push(relative.to_string_lossy().into_owned());
            if files.len() >= MAX_PROJECT_FILES {
                if index + 1 < entries.len() {
                    return Ok((files, true));
                }
                break;
            }
        }
    }
    let truncated = !dirs.is_empty();
    Ok((files, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_reads_numbers_by_value() {
        let mut names = vec![
            "part-2-chapter-10",
            "part-10-chapter-1",
            "part-2-chapter-2",
            "part-2-chapter-999999999999999999999999999999",
        ];
        names.sort_by(|a, b| compare_natural_names(a.as_bytes(), b.as_bytes()));
        assert_eq!(
            names,
            [
                "part-2-chapter-2",
                "part-2-chapter-10",
                "part-2-chapter-999999999999999999999999999999",
                "part-10-chapter-1",
            ]
        );
        let mut names = vec![
            "chapter-100.md",
            "chapter-11.md",
            "chapter-09.md",
            "chapter-10.md",
            "Chapter-2.md",
        ];
        names.sort_by(|a, b| compare_natural_names(a.as_bytes(), b.as_bytes()));
        assert_eq!(
            names,
            [
                "Chapter-2.md",
                "chapter-09.md",
                "chapter-10.md",
                "chapter-11.md",
                "chapter-100.md"
            ]
        );
        assert_eq!(compare_natural_names(b"a", b"A"), Ordering::Greater);
        assert_eq!(compare_natural_names(b"a01", b"a1"), Ordering::Less);
    }

    #[test]
    fn the_name_parser_keeps_only_plain_names_and_extensions() {
        let names = IgnoreNames::parse(
            "# comment\r\nsecret.txt\n*.log\n!keep.log\nnested/*.tmp\nbuild/\n*.\n*.a*b\n  spaced  \n",
        );
        for ignored in ["secret.txt", "a.log", "build", ".git", "spaced"] {
            assert!(names.matches(OsStr::new(ignored)), "{ignored}");
        }
        for kept in ["keep", "x.tmp", "x.", "x.ab", "app.ts"] {
            assert!(!names.matches(OsStr::new(kept)), "{kept}");
        }
    }

    #[test]
    fn roots_that_are_never_indexed() {
        let home = Path::new("/home/me");
        for os in [HostOs::MacOs, HostOs::Linux] {
            assert!(!indexable_root(Path::new("/"), home, os));
            assert!(!indexable_root(home, home, os));
            assert!(!indexable_root(Path::new("/Users"), home, os));
            assert!(!indexable_root(Path::new("/Users/"), home, os));
            assert!(!indexable_root(Path::new("/home/me/Some.app"), home, os));
            assert!(indexable_root(Path::new("/home/me/project"), home, os));
        }
        assert!(!indexable_root(&home.join("Library"), home, HostOs::MacOs));
        assert!(indexable_root(&home.join("Library"), home, HostOs::Linux));
        assert!(!indexable_root(Path::new("/System"), home, HostOs::MacOs));
    }

    #[test]
    fn git_paths_are_filtered_and_capped() {
        let (files, truncated) = project_files(
            b"a.ts\0sub/\0node_modules/x.js\0src/.DS_Store\0src/main.ts\0\0",
            true,
        );
        assert_eq!(files, ["a.ts", "src/main.ts"]);
        assert!(!truncated);
        let many: Vec<u8> = (0..=MAX_PROJECT_FILES)
            .flat_map(|index| format!("f{index}\0").into_bytes())
            .collect();
        let (files, truncated) = project_files(&many, true);
        assert_eq!(files.len(), MAX_PROJECT_FILES);
        assert!(truncated);
    }
}
