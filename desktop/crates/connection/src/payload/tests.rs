use std::path::{Path, PathBuf};

use super::*;

const PRODUCT: &str = "Minicode Native";

fn target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "darwin-arm64",
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        other => panic!("no payload target for {other:?}"),
    }
}

fn payload(dir: &Path) -> PathBuf {
    let bin = dir.join(target()).join("minicode-host");
    std::fs::create_dir_all(bin.parent().expect("a target folder")).expect("the payload");
    std::fs::write(&bin, "").expect("a synthetic host");
    std::fs::write(
        dir.join("manifest.json"),
        format!(
            "{{\"version\":1,\"files\":{{\"{}/minicode-host\":{{}}}}}}",
            target()
        ),
    )
    .expect("the manifest");
    bin
}

fn broken(dir: &Path) {
    std::fs::create_dir_all(dir).expect("a payload folder");
    std::fs::write(dir.join("manifest.json"), "{\"version\":1,\"files\":{}}").expect("a manifest");
}

fn env(root: &Path) -> Env {
    Env {
        host_bin: None,
        appdir: None,
        root: root.to_owned(),
    }
}

#[test]
fn an_app_bundle_reads_its_resources_payload() {
    let tree = tempfile::tempdir().expect("a tree");
    let contents = tree
        .path()
        .join("Applications/Minicode Native.app/Contents");
    let bin = payload(&contents.join("Resources/host-payload"));
    let exe = contents.join("MacOS/minicode-native");
    assert_eq!(bundled_host(&exe, PRODUCT, &env(tree.path())), Ok(bin));
}

#[test]
fn an_appimage_reads_its_appdir_payload_before_a_system_one() {
    let tree = tempfile::tempdir().expect("a tree");
    let appdir = tree.path().join("tmp/.mount_minicode");
    let bin = payload(&appdir.join("usr/lib").join(PRODUCT).join("host-payload"));
    payload(
        &tree
            .path()
            .join("usr/lib")
            .join(PRODUCT)
            .join("host-payload"),
    );
    let found = bundled_host(
        &appdir.join("usr/bin/minicode-native"),
        PRODUCT,
        &Env {
            appdir: Some(appdir.clone()),
            ..env(tree.path())
        },
    );
    assert_eq!(found, Ok(bin));
}

#[test]
fn a_broken_appimage_payload_fails_without_using_the_system_one() {
    let tree = tempfile::tempdir().expect("a tree");
    let appdir = tree.path().join("tmp/.mount_minicode");
    let dir = appdir.join("usr/lib").join(PRODUCT).join("host-payload");
    broken(&dir);
    payload(
        &tree
            .path()
            .join("usr/lib")
            .join(PRODUCT)
            .join("host-payload"),
    );
    let found = bundled_host(
        &appdir.join("usr/bin/minicode-native"),
        PRODUCT,
        &Env {
            appdir: Some(appdir.clone()),
            ..env(tree.path())
        },
    )
    .expect_err("a broken AppImage payload");
    assert!(
        matches!(&found, PayloadError::Broken { layout: Layout::AppImage, path, .. } if *path == dir),
        "{found:?}"
    );
    let message = found.to_string();
    assert!(message.contains("AppImage") && message.contains(&dir.display().to_string()));
}

#[test]
fn a_system_install_reads_usr_lib_from_usr_bin_or_its_own_folder() {
    let tree = tempfile::tempdir().expect("a tree");
    let bin = payload(
        &tree
            .path()
            .join("usr/lib")
            .join(PRODUCT)
            .join("host-payload"),
    );
    for exe in [
        tree.path().join("usr/bin/minicode-native"),
        tree.path()
            .join("usr/lib")
            .join(PRODUCT)
            .join("minicode-native"),
    ] {
        assert_eq!(
            bundled_host(&exe, PRODUCT, &env(tree.path())),
            Ok(bin.clone()),
            "{}",
            exe.display()
        );
    }
}

#[test]
fn a_payload_beside_a_development_binary_is_ignored() {
    let tree = tempfile::tempdir().expect("a tree");
    let checkout = tree.path().join("checkout/desktop/target/debug");
    payload(&checkout.join("host-payload"));
    let found = bundled_host(
        &checkout.join("minicode-native"),
        PRODUCT,
        &env(tree.path()),
    );
    assert!(
        matches!(&found, Err(PayloadError::NoLayout { .. })),
        "{found:?}"
    );
}

#[test]
fn the_override_wins_over_the_running_layout() {
    let tree = tempfile::tempdir().expect("a tree");
    let contents = tree.path().join("Minicode Native.app/Contents");
    payload(&contents.join("Resources/host-payload"));
    let chosen = tree.path().join("dev/minicode-host");
    let found = bundled_host(
        &contents.join("MacOS/minicode-native"),
        PRODUCT,
        &Env {
            host_bin: Some(chosen.clone()),
            ..env(tree.path())
        },
    );
    assert_eq!(found, Ok(chosen));
}
