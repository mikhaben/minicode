use std::ffi::OsString;
use std::path::{Path, PathBuf};

use minicode_kernel::EnvMap;
use minicode_platform::process::binaries::{file_contains, resolve_named};

fn cursor(candidate: &Path, name: &str) -> bool {
    name != "agent"
        || std::fs::read_link(candidate).is_ok_and(|target| {
            target
                .to_string_lossy()
                .to_lowercase()
                .contains("cursor-agent")
        })
        || file_contains(candidate, &["cursor-agent"], 64 * 1024)
}

fn fx(candidate: &Path, _name: &str) -> bool {
    file_contains(
        candidate,
        &["vercel-labs/fx", "fx_model", "createfxagent", "fx acp"],
        u64::MAX,
    )
}

fn env_with_path(dirs: &[&Path]) -> EnvMap {
    let path = std::env::join_paths(dirs).expect("join");
    EnvMap([(OsString::from("PATH"), path)].into_iter().collect())
}

fn write_executable(path: &Path, text: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(path, text).expect("write");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[tokio::test]
async fn thin_pi_launchers_require_an_exact_nearest_package_name() {
    use minicode_platform::process::{BinaryQuery, LoginEnvironment, resolve_binary};
    const NAME: &str = "harness::binaries::thin_pi_launchers_require_an_exact_nearest_package_name";
    if std::env::var_os("TA_ROOTED").is_none() {
        let sandbox = crate::support::sandbox::Sandbox::new();
        let result = sandbox
            .command(std::env::current_exe().expect("exe"))
            .args(["--exact", NAME, "--nocapture"])
            .env("TA_ROOTED", "1")
            .output()
            .expect("rooted child");
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let root = minicode_kernel::testing::test_root().expect("root");
    for (index, package) in [
        "@earendil-works/pi-coding-agent",
        "@mariozechner/pi-coding-agent",
        "@earendil-works/pi-coding-agent-extra",
    ]
    .iter()
    .enumerate()
    {
        let dir = root.join(format!("package-{index}"));
        let target = dir.join("dist/bundle/cli.js");
        write_executable(
            &target,
            b"#!/bin/sh\n[ \"$1\" = --version ] && echo 1.2.3\n",
        );
        std::fs::write(
            dir.join("package.json"),
            serde_json::json!({"name":package}).to_string(),
        )
        .expect("manifest");
        let path = dir.join("bin/pi");
        std::fs::create_dir(path.parent().expect("parent")).expect("bin");
        std::os::unix::fs::symlink(&target, &path).expect("npm symlink");
        let inherited = EnvMap(std::env::vars_os().collect());
        let login = LoginEnvironment::new(None, true).with_inherited(inherited);
        let query = BinaryQuery {
            name: "pi",
            also: &[],
            configured: Some(&path),
            version_names_itself: false,
            markers: &["marker-not-in-thin-launcher"],
            package_names: &[
                "@earendil-works/pi-coding-agent",
                "@mariozechner/pi-coding-agent",
            ],
            help_markers: &[],
            native_place: &[],
        };
        let result = resolve_binary(query, &login, &crate::support::guard()).await;
        if index < 2 {
            assert_eq!(result.expect("thin supported launcher"), path);
        } else {
            assert!(matches!(
                result,
                Err(minicode_platform::process::BinaryError::Invalid { .. })
            ));
        }
    }
}

#[test]
fn an_agent_without_the_marker_is_skipped_for_cursor_agent() {
    let home = tempfile::tempdir().expect("home");
    let path_dir = home.path().join("bin");
    let other_agent = path_dir.join("agent");
    write_executable(&other_agent, b"#!/bin/sh\necho some other agent\n");
    let cursor_agent = home.path().join(".local/bin/cursor-agent");
    write_executable(&cursor_agent, b"#!/bin/sh\n");
    let found = resolve_named(
        &["cursor-agent", "agent"],
        &[home.path().join(".local/bin")],
        &env_with_path(&[&path_dir]),
        &cursor,
    );
    assert_eq!(found, Ok(cursor_agent));
}

#[test]
fn fx_without_a_marker_is_skipped() {
    let home = tempfile::tempdir().expect("home");
    let viewer = home.path().join("bin/fx");
    write_executable(&viewer, b"#!/usr/bin/env node\n// terminal JSON viewer\n");
    let agent = home.path().join(".fx/bin/fx");
    write_executable(
        &agent,
        b"#!/usr/bin/env node\nexport function createFxAgent() {}\n",
    );
    let env = env_with_path(&[&home.path().join("bin")]);
    assert_eq!(
        resolve_named(&["fx"], &[home.path().join(".fx/bin")], &env, &fx),
        Ok(agent)
    );
    assert_eq!(
        resolve_named(&["fx"], &[], &env, &fx),
        Err(vec![home.path().join("bin")])
    );
}

#[test]
fn only_executable_files_count_and_searched_dirs_are_listed_once() {
    let home = tempfile::tempdir().expect("home");
    let a = home.path().join("a");
    let b = home.path().join("b");
    std::fs::create_dir_all(a.join("tool")).expect("a directory named like the tool");
    std::fs::create_dir_all(&b).expect("b");
    std::fs::write(b.join("tool"), b"not executable").expect("write");
    let missing = home.path().join("missing");
    let env = env_with_path(&[&a, &b, &a]);
    let quoted = PathBuf::from(format!("\"{}\"", missing.display()));
    assert_eq!(
        resolve_named(&["tool"], &[quoted, b.clone()], &env, &|_, _| true),
        Err(vec![a, b, missing])
    );
}

#[test]
fn markers_are_found_across_reads_and_only_within_the_cap() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("bin");
    let mut bytes = vec![b'.'; 64 * 1024 - 4];
    bytes.extend_from_slice(b"PI-CODING-AGENT");
    std::fs::write(&path, &bytes).expect("write");
    assert!(file_contains(&path, &["pi-coding-agent"], 128 * 1024));
    assert!(!file_contains(&path, &["pi-coding-agent"], 64 * 1024));
    assert!(!file_contains(&dir.path().join("absent"), &["x"], 10));
}

#[test]
fn agy_from_its_official_installer_is_found_in_the_home_folder_once_it_exists() {
    let home = tempfile::tempdir().expect("home");
    let harness = minicode_integrations::antigravity::harness();
    let name = harness.descriptor().binary.name;
    let mut env = env_with_path(&[&home.path().join("empty")]);
    env.0
        .insert(OsString::from("HOME"), home.path().as_os_str().to_owned());
    let dirs: Vec<PathBuf> = minicode_platform::process::install_dirs(Some(home.path()), &env)
        .into_iter()
        .filter(|dir| dir.starts_with(home.path()))
        .collect();
    let installed = home.path().join(".local/bin").join(name);
    let searched = resolve_named(&[name], &dirs, &env, &|_, _| true).expect_err("absent");
    assert!(searched.contains(&home.path().join(".local/bin")));
    write_executable(&installed, b"#!/bin/sh\necho 1.0.0\n");
    assert_eq!(
        resolve_named(&[name], &dirs, &env, &|_, _| true),
        Ok(installed)
    );
}
