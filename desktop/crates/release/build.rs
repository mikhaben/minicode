use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let dir = Path::new(&dir);
    if let Some(git_dir) = git(dir, &["rev-parse", "--absolute-git-dir"]) {
        for watched in ["HEAD", "logs/HEAD", "index"] {
            println!("cargo:rerun-if-changed={git_dir}/{watched}");
        }
    }
    let head = git(dir, &["log", "-1", "--format=%H %ct"]);
    let (commit, committed_at) = head
        .as_deref()
        .and_then(|head| head.split_once(' '))
        .map_or((String::new(), String::new()), |(commit, at)| {
            (commit.to_owned(), at.to_owned())
        });
    let dirty = git(dir, &["status", "--porcelain", "--untracked-files=no"])
        .is_some_and(|status| !status.is_empty());
    println!("cargo:rustc-env=MINICODE_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=MINICODE_BUILD_COMMITTED_AT={committed_at}");
    println!("cargo:rustc-env=MINICODE_BUILD_DIRTY={dirty}");
}
