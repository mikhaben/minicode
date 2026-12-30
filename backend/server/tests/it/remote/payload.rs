use std::fs;
use std::io::Read;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use minicode_host::internals::cli::DataDir;
use minicode_host::internals::payload::{
    ReleasePayload, install_runtime, read_payload, verify_target,
};
use minicode_kernel::error::ErrorCode;
use minicode_platform::fs::ensure_private_dir;
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::support::sandbox::Sandbox;
use crate::support::{FAKE, HOST};

const RELEASE_BYTES: &[u8] = b"verified release file";

const RELEASE_VERSION: &str = "0.2.0";

#[test]
fn setup_probe_reads_the_current_build_not_the_runtime_pointer() {
    let sandbox = Sandbox::new();
    let base = sandbox
        .home()
        .join(minicode_platform::payload::HOST_DATA_DIR);
    ensure_private_dir(&base).unwrap();
    let runtime = sandbox.root().join("runtime-a");
    ensure_private_dir(&runtime).unwrap();
    fs::write(runtime.join("version.json"), br#"{"buildId":"build-a"}"#).unwrap();
    fs::write(base.join("runtime-path"), runtime.display().to_string()).unwrap();
    let probe = || {
        let output = sandbox
            .command("/bin/sh")
            .arg("-c")
            .arg(minicode_remote::upload::probe_script())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(!probe().contains("build-a"));
    ensure_private_dir(&base.join("current")).unwrap();
    fs::write(
        base.join("current/version.json"),
        br#"{"buildId":"build-b"}"#,
    )
    .unwrap();
    let current = probe();
    assert!(current.contains("build-b"), "{current}");
    assert!(!current.contains("build-a"), "{current}");
}

fn fixture(sandbox: &Sandbox) -> PathBuf {
    fixture_at(sandbox, RELEASE_VERSION, true)
}

fn fixture_at(sandbox: &Sandbox, version: &str, apple_present: bool) -> PathBuf {
    let root = sandbox.root().join("payload");
    ensure_private_dir(&root).unwrap();
    let host = if apple_present {
        fs::read(HOST).unwrap()
    } else {
        RELEASE_BYTES.to_vec()
    };
    let info = if apple_present {
        b"Info.plist"
    } else {
        RELEASE_BYTES
    };
    let seal = if apple_present {
        b"CodeResources"
    } else {
        RELEASE_BYTES
    };
    if apple_present {
        ensure_private_dir(&root.join("darwin-arm64")).unwrap();
        for (file, bytes) in [
            ("minicode-host", host.as_slice()),
            ("Info.plist", info),
            ("CodeResources", seal),
        ] {
            let path = root.join("darwin-arm64").join(file);
            fs::write(&path, bytes).unwrap();
            fs::set_permissions(
                path,
                fs::Permissions::from_mode(minicode_platform::payload::file_mode(file)),
            )
            .unwrap();
        }
    }
    let entry = |bytes: &[u8], mode: u32| {
        json!({
            "sha256": hex::encode(Sha256::digest(bytes)), "size": bytes.len(), "mode": mode,
        })
    };
    let manifest = serde_json::to_vec(&json!({ "version": 1, "files": {
        "darwin-arm64/minicode-host": entry(&host, 0o700),
        "darwin-arm64/Info.plist": entry(info, 0o600),
        "darwin-arm64/CodeResources": entry(seal, 0o600),
        "linux-x64/minicode-host": entry(RELEASE_BYTES, 0o700),
        "linux-arm64/minicode-host": entry(RELEASE_BYTES, 0o700),
    }}))
    .unwrap();
    fs::write(root.join("manifest.json"), &manifest).unwrap();
    fs::write(
        root.join("version.json"),
        serde_json::to_vec(&json!({
            "version": version,
            "buildId": hex::encode(Sha256::digest(&manifest)),
            "protocol": minicode_protocol::PROTOCOL_GENERATION,
        }))
        .unwrap(),
    )
    .unwrap();
    root
}

fn source(sandbox: &Sandbox, repo: Option<&'static str>, failure: Option<&str>) -> ReleasePayload {
    let tool = sandbox.root().join("gh");
    symlink(FAKE, &tool).unwrap();
    let asset = sandbox.root().join("release-binary");
    fs::write(&asset, RELEASE_BYTES).unwrap();
    let mut env = sandbox.env();
    for (key, path) in [
        ("MINICODE_GH_BINARY", tool),
        ("MINICODE_FAKE_RELEASE_FILE", asset),
        (
            "MINICODE_FAKE_RELEASE_LOG",
            sandbox.root().join("gh-calls.jsonl"),
        ),
    ] {
        env.0.insert(key.into(), path.into_os_string());
    }
    if let Some(failure) = failure {
        env.0
            .insert("MINICODE_FAKE_RELEASE_STDERR".into(), failure.into());
    }
    let login = Arc::new(LoginEnvironment::new(None, true).with_inherited(env));
    let git = GitRunner::with_user_umask(login, crate::support::guard(), 0o022).unwrap();
    ReleasePayload::new(sandbox.root().join("data"), git, repo)
}

#[test]
fn partial_payload_installs_and_runs_its_native_binary() {
    if (std::env::consts::OS, std::env::consts::ARCH) != ("macos", "aarch64") {
        return;
    }
    let sandbox = Sandbox::new();
    let payload = read_payload(&fixture_at(&sandbox, env!("CARGO_PKG_VERSION"), true))
        .unwrap()
        .unwrap();
    let installed = install_runtime(
        &payload,
        &DataDir::new(sandbox.root().join("data")),
        "darwin-arm64",
    )
    .unwrap();
    assert_eq!(
        installed.absent,
        ["linux-arm64/minicode-host", "linux-x64/minicode-host"]
    );
    assert!(!installed.path.join("linux-x64").exists());
    let copied = read_payload(&installed.path).unwrap().unwrap();
    verify_target(&copied, "darwin-arm64").unwrap();
    let output = sandbox
        .command(installed.path.join("darwin-arm64/minicode-host"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(&payload.version.build_id));
}

#[tokio::test]
async fn missing_target_downloads_once_and_archives_verified_cached_bytes() {
    let sandbox = Sandbox::new();
    let payload = read_payload(&fixture(&sandbox)).unwrap().unwrap();
    let source = source(&sandbox, Some("fixture/daemon-releases"), None);
    let build = payload.version.build_id.clone();
    tokio::task::spawn_blocking(move || {
        for _ in 0..2 {
            let prepared = source
                .prepare_payload(
                    &payload,
                    "linux-x64",
                    &tokio_util::sync::CancellationToken::new(),
                )
                .unwrap();
            let mut archive = tar::Archive::new(prepared.file);
            let mut names = Vec::new();
            for member in archive.entries().unwrap() {
                let mut member = member.unwrap();
                let name = member.path().unwrap().to_string_lossy().into_owned();
                if name == "linux-x64/minicode-host" {
                    let mut bytes = Vec::new();
                    member.read_to_end(&mut bytes).unwrap();
                    assert_eq!(bytes, RELEASE_BYTES);
                }
                names.push(name);
            }
            assert_eq!(
                names,
                ["manifest.json", "version.json", "linux-x64/minicode-host"]
            );
        }
    })
    .await
    .unwrap();
    let calls = fs::read_to_string(sandbox.root().join("gh-calls.jsonl")).unwrap();
    assert_eq!(calls.lines().count(), 1);
    let args: Vec<String> = serde_json::from_str(calls.lines().next().unwrap()).unwrap();
    assert_eq!(
        &args[..8],
        [
            "release",
            "download",
            &format!("v{RELEASE_VERSION}"),
            "--repo",
            "fixture/daemon-releases",
            "--pattern",
            "minicode-host-linux-x64",
            "--dir"
        ]
    );
    let cached = sandbox
        .root()
        .join("data/payload-cache")
        .join(build)
        .join("linux-x64/minicode-host");
    assert_eq!(fs::read(&cached).unwrap(), RELEASE_BYTES);
    assert_eq!(
        fs::metadata(cached).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[tokio::test]
async fn a_missing_apple_target_fetches_its_bundle_files() {
    let sandbox = Sandbox::new();
    let payload = read_payload(&fixture_at(&sandbox, RELEASE_VERSION, false))
        .unwrap()
        .unwrap();
    let source = source(&sandbox, Some("fixture/daemon-releases"), None);
    let build = payload.version.build_id.clone();
    let modes = tokio::task::spawn_blocking(move || {
        let prepared = source
            .prepare_payload(
                &payload,
                "darwin-arm64",
                &tokio_util::sync::CancellationToken::new(),
            )
            .unwrap();
        let mut archive = tar::Archive::new(prepared.file);
        archive
            .entries()
            .unwrap()
            .map(|member| {
                let member = member.unwrap();
                let name = member.path().unwrap().to_string_lossy().into_owned();
                (name, member.header().mode().unwrap())
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap();
    assert_eq!(
        modes,
        [
            ("manifest.json".to_owned(), 0o600),
            ("version.json".to_owned(), 0o600),
            ("darwin-arm64/minicode-host".to_owned(), 0o700),
            ("darwin-arm64/Info.plist".to_owned(), 0o600),
            ("darwin-arm64/CodeResources".to_owned(), 0o600),
        ]
    );
    let calls = fs::read_to_string(sandbox.root().join("gh-calls.jsonl")).unwrap();
    let patterns: Vec<String> = calls
        .lines()
        .map(|line| {
            let args: Vec<String> = serde_json::from_str(line).unwrap();
            args[6].clone()
        })
        .collect();
    assert_eq!(
        patterns,
        [
            "minicode-host-darwin-arm64",
            "Info.plist-darwin-arm64",
            "CodeResources-darwin-arm64"
        ]
    );
    let cache = sandbox
        .root()
        .join("data/payload-cache")
        .join(build)
        .join("darwin-arm64");
    for (file, mode) in [
        ("minicode-host", 0o700),
        ("Info.plist", 0o600),
        ("CodeResources", 0o600),
    ] {
        let metadata = fs::metadata(cache.join(file)).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, mode, "{file}");
    }
}

#[tokio::test]
async fn hash_mismatch_refuses_archive_and_removes_download() {
    let sandbox = Sandbox::new();
    let payload = read_payload(&fixture(&sandbox)).unwrap().unwrap();
    let source = source(&sandbox, Some("fixture/daemon-releases"), None);
    fs::write(sandbox.root().join("release-binary"), b"wrong bytes").unwrap();
    let cache = sandbox
        .root()
        .join("data/payload-cache")
        .join(&payload.version.build_id)
        .join("linux-x64");
    let error = tokio::task::spawn_blocking(move || {
        source
            .prepare_payload(
                &payload,
                "linux-x64",
                &tokio_util::sync::CancellationToken::new(),
            )
            .err()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(error.code, ErrorCode::Unavailable);
    assert_eq!(error.reason.as_deref(), Some("payload_hash_mismatch"));
    assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
}

#[tokio::test]
async fn gh_failure_preserves_stderr_only_in_the_error_and_discards_partial_file() {
    let sandbox = Sandbox::new();
    let payload = read_payload(&fixture(&sandbox)).unwrap().unwrap();
    let source = source(
        &sandbox,
        Some("fixture/daemon-releases"),
        Some("login required: private detail"),
    );
    let cache = sandbox
        .root()
        .join("data/payload-cache")
        .join(&payload.version.build_id)
        .join("linux-x64");
    let logs = Logs::default();
    let capture = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || capture.clone())
        .finish();
    let error = tokio::task::spawn_blocking(move || {
        tracing::subscriber::with_default(subscriber, || {
            source
                .prepare_payload(
                    &payload,
                    "linux-x64",
                    &tokio_util::sync::CancellationToken::new(),
                )
                .err()
                .unwrap()
        })
    })
    .await
    .unwrap();
    assert_eq!(error.code, ErrorCode::Unavailable);
    assert_eq!(error.reason.as_deref(), Some("payload_fetch_failed"));
    assert!(error.message.contains("login required: private detail"));
    assert!(!String::from_utf8_lossy(&logs.0.lock().unwrap()).contains("private detail"));
    assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
}

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn download_deadline_cancels_gh_and_discards_partial_file() {
    download_stops(false).await;
}

#[tokio::test]
async fn setup_cancel_cancels_gh_and_discards_partial_file() {
    download_stops(true).await;
}

async fn download_stops(setup_cancel: bool) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let sandbox = Sandbox::new();
    let payload = read_payload(&fixture(&sandbox)).unwrap().unwrap();
    let socket = sandbox.root().join("download.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let tool = sandbox.root().join("gh");
    symlink(FAKE, &tool).unwrap();
    let asset = sandbox.root().join("release-binary");
    fs::write(&asset, RELEASE_BYTES).unwrap();
    let mut env = sandbox.env();
    for (key, path) in [
        ("MINICODE_GH_BINARY", tool),
        ("MINICODE_FAKE_RELEASE_FILE", asset),
        (
            "MINICODE_FAKE_RELEASE_LOG",
            sandbox.root().join("gh-calls.jsonl"),
        ),
        ("MINICODE_FAKE_RELEASE_SOCKET", socket),
    ] {
        env.0.insert(key.into(), path.into_os_string());
    }
    let login = Arc::new(LoginEnvironment::new(None, true).with_inherited(env));
    let git = GitRunner::with_user_umask(login, crate::support::guard(), 0o022).unwrap();
    let source = ReleasePayload::new(
        sandbox.root().join("data"),
        git,
        Some("fixture/daemon-releases"),
    );
    let cache = sandbox
        .root()
        .join("data/payload-cache")
        .join(&payload.version.build_id)
        .join("linux-x64");
    let cancel = tokio_util::sync::CancellationToken::new();
    let preparing_cancel = cancel.clone();
    let mut preparing = tokio::task::spawn_blocking(move || {
        source.prepare_payload(&payload, "linux-x64", &preparing_cancel)
    });
    let (stream, _) = listener.accept().await.unwrap();
    let mut stream = BufReader::new(stream);
    let mut ready = String::new();
    stream.read_line(&mut ready).await.unwrap();
    assert_eq!(ready, "ready\n");
    if setup_cancel {
        cancel.cancel();
    } else {
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(240)).await;
        tokio::time::resume();
    }
    let result = tokio::time::timeout(crate::support::daemon::DAEMON_WAIT, &mut preparing).await;
    let result = match result {
        Ok(result) => result.unwrap(),
        Err(_) => {
            use tokio::io::AsyncWriteExt;
            stream.get_mut().write_all(b"x").await.unwrap();
            drop(preparing.await.unwrap());
            panic!("setup cancel did not stop the downloader within DAEMON_WAIT");
        }
    };
    let error = result.err().expect("preparation was cancelled");
    if setup_cancel {
        assert_eq!(error.code, ErrorCode::Cancelled);
    } else {
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert_eq!(error.reason.as_deref(), Some("payload_fetch_failed"));
        assert!(error.message.contains("payload_download_seconds=240"));
    }
    assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    let mut trailing = String::new();
    assert_eq!(
        stream.read_line(&mut trailing).await.unwrap(),
        0,
        "cancelled gh still owns its socket"
    );
}

#[tokio::test]
async fn no_release_repository_keeps_existing_reason_and_local_alternative() {
    let sandbox = Sandbox::new();
    let payload = read_payload(&fixture(&sandbox)).unwrap().unwrap();
    let source = source(&sandbox, None, None);
    let error = tokio::task::spawn_blocking(move || {
        source
            .prepare_payload(
                &payload,
                "linux-x64",
                &tokio_util::sync::CancellationToken::new(),
            )
            .err()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(error.code, ErrorCode::Unsupported);
    assert_eq!(error.reason.as_deref(), Some("payload_target_missing"));
    assert!(
        error
            .message
            .contains("run backend/scripts/install-linux-build-tools.sh once"),
        "{}",
        error.message
    );
    assert!(!sandbox.root().join("gh-calls.jsonl").exists());
}

#[tokio::test]
async fn a_development_build_never_downloads_a_release() {
    let sandbox = Sandbox::new();
    let payload = read_payload(&fixture_at(&sandbox, "0.2.0-dev", true))
        .unwrap()
        .unwrap();
    let source = source(&sandbox, Some("fixture/daemon-releases"), None);
    let error = tokio::task::spawn_blocking(move || {
        source
            .prepare_payload(
                &payload,
                "linux-x64",
                &tokio_util::sync::CancellationToken::new(),
            )
            .err()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(error.code, ErrorCode::Unsupported);
    assert_eq!(error.reason.as_deref(), Some("payload_target_missing"));
    assert!(
        error.message.contains("development build (0.2.0-dev)"),
        "{}",
        error.message
    );
    assert!(!sandbox.root().join("gh-calls.jsonl").exists());
}
