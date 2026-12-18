use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use anyhow::{Context, Result, bail};

const DOCKERFILE: &str = "xtask/docker/linux-check.Dockerfile";

const ARCHES: [(&str, &str); 2] = [("arm64", "arm64"), ("amd64", "amd64 (emulated)")];

pub(crate) fn linux_check(repo: &Path) -> Result<bool> {
    let registry = cargo_home()?.join("registry");
    if !registry.is_dir() {
        bail!(
            "linux-check: no cargo registry at {}; run `cargo fetch --locked` first",
            registry.display()
        );
    }
    let mut all_ok = true;
    for (arch, label) in ARCHES {
        let image = format!("minicode-linux-check:{arch}");
        println!(
            "linux-check: building the {label} image (network: pulls rust:1.99 and installs the pinned cargo-nextest; the only network use)"
        );
        let started = Instant::now();
        let built = Command::new("docker")
            .args([
                "build",
                "--platform",
                &format!("linux/{arch}"),
                "-t",
                &image,
            ])
            .arg("-f")
            .arg(repo.join(DOCKERFILE))
            .arg(repo.join("xtask/docker"))
            .status()
            .context("starting docker build")?
            .success();
        if !built {
            println!("linux-check: {arch} image build failed");
            all_ok = false;
            continue;
        }
        println!(
            "linux-check: {arch} image ready in {:.1} s",
            started.elapsed().as_secs_f64()
        );

        let started = Instant::now();
        let (ok, failed) =
            run_streaming(Command::new("docker").args(run_args(arch, &image, repo, &registry)))?;
        let seconds = started.elapsed().as_secs_f64();
        for test in &failed {
            println!("{label}: {test}");
        }
        if ok {
            println!("linux-check: {arch} ok in {seconds:.1} s");
        } else {
            println!("linux-check: {arch} failed in {seconds:.1} s");
            all_ok = false;
        }
    }
    println!("linux-check: {}", if all_ok { "ok" } else { "failed" });
    Ok(all_ok)
}

fn cargo_home() -> Result<PathBuf> {
    if let Some(home) = std::env::var_os("CARGO_HOME") {
        return Ok(PathBuf::from(home));
    }
    let home =
        std::env::var_os("HOME").context("linux-check: neither CARGO_HOME nor HOME is set")?;
    Ok(PathBuf::from(home).join(".cargo"))
}

fn run_args(arch: &str, image: &str, repo: &Path, registry: &Path) -> Vec<String> {
    [
        "run",
        "--rm",
        "--platform",
        &format!("linux/{arch}"),
        "--network",
        "none",
        "--mount",
        &format!("type=bind,src={},dst=/work,readonly", repo.display()),
        "--mount",
        &format!(
            "type=bind,src={},dst=/usr/local/cargo/registry,readonly",
            registry.display()
        ),
        "--mount",
        &format!("type=volume,src=minicode-linux-target-{arch},dst=/target"),
        "--env",
        "CARGO_TARGET_DIR=/target",
        "--env",
        "MINICODE_TEST=1",
        "--workdir",
        "/work",
        image,
        "cargo",
        "nextest",
        "run",
        "--workspace",
        "--locked",
        "--offline",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn run_streaming(command: &mut Command) -> Result<(bool, Vec<String>)> {
    let mut child = command
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {command:?}"))?;
    let mut lines = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        for line in BufReader::new(stderr).lines() {
            let line = line.context("reading docker output")?;
            eprintln!("{line}");
            lines.push(line);
        }
    }
    let ok = child.wait().context("waiting for docker")?.success();
    Ok((ok, failed_tests(&lines)))
}

fn failed_tests(lines: &[String]) -> Vec<String> {
    let Some(summary) = lines
        .iter()
        .position(|line| line.trim_start().starts_with("Summary ["))
    else {
        return Vec::new();
    };
    lines[summary + 1..]
        .iter()
        .filter_map(|line| {
            let line = line.trim();
            let (status, rest) = line.split_once(" [")?;
            let is_status = !status.is_empty()
                && status
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-' || c == ' ');
            if !is_status {
                return None;
            }
            let (_, test) = rest.split_once("] ")?;
            let test = match test.split_once(") ") {
                Some((counter, name)) if counter.starts_with('(') => name,
                _ => test,
            };
            Some(test.trim().to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_is_offline_without_network_and_mounts_sources_read_only() {
        let args = run_args(
            "amd64",
            "minicode-linux-check:amd64",
            Path::new("/repo"),
            Path::new("/home/me/.cargo/registry"),
        );
        let joined = args.join(" ");
        assert!(joined.contains("--network none"), "{joined}");
        assert!(
            joined.ends_with("cargo nextest run --workspace --locked --offline"),
            "{joined}"
        );
        assert!(
            joined.contains("type=bind,src=/repo,dst=/work,readonly"),
            "{joined}"
        );
        assert!(
            joined.contains(
                "type=bind,src=/home/me/.cargo/registry,dst=/usr/local/cargo/registry,readonly"
            ),
            "{joined}"
        );
        assert!(
            joined.contains("type=volume,src=minicode-linux-target-amd64,dst=/target"),
            "{joined}"
        );
        assert!(joined.contains("CARGO_TARGET_DIR=/target"), "{joined}");
        assert!(joined.contains("MINICODE_TEST=1"), "{joined}");
    }

    #[test]
    fn failed_tests_come_from_the_summary_only() {
        let output = [
            "        PASS [   0.004s] (1/4) minicode-host::it store::opens",
            "        FAIL [   0.010s] (2/4) minicode-host::it process::kills_tree",
            "────────────",
            "     Summary [   0.120s] 4 tests run: 1 passed, 3 failed, 0 skipped",
            "        FAIL [   0.010s] (2/4) minicode-host::it process::kills_tree",
            "     TIMEOUT [ 180.002s] (3/4) minicode-host::it pty::echoes",
            "     SIGSEGV [   0.002s] minicode-host kernel::testing::tests::pause",
            "error: test run failed",
        ]
        .map(str::to_owned);
        assert_eq!(
            failed_tests(&output),
            [
                "minicode-host::it process::kills_tree",
                "minicode-host::it pty::echoes",
                "minicode-host kernel::testing::tests::pause",
            ]
        );
    }
}
