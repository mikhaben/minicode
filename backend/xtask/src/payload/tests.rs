use super::publish::parse_stamp;
use super::*;

#[test]
fn removed_web_option_is_unknown_before_building() {
    let root = tempfile::tempdir().unwrap();
    let error = payload(&["--web-dist".to_owned(), "dist".to_owned()], root.path()).unwrap_err();
    assert!(error.to_string().starts_with("unknown argument --web-dist"));
    assert!(!root.path().join("target").exists());
}

fn asset_fixture(root: &Path) -> PathBuf {
    let payload = root.join("payload");
    let mut files = BTreeMap::new();
    for target in ["darwin-arm64", "linux-x64", "linux-arm64"] {
        fs::create_dir_all(payload.join(target)).unwrap();
        for file in target_file_names(target) {
            let bytes = format!("release {file} for {target}").into_bytes();
            fs::write(payload.join(target).join(file), &bytes).unwrap();
            files.insert(
                format!("{target}/{file}"),
                FileEntry {
                    size: bytes.len() as u64,
                    sha256: hex::encode(Sha256::digest(&bytes)),
                    mode: file_mode(file),
                },
            );
        }
    }
    let manifest = serde_json::to_vec(&Manifest {
        version: MANIFEST_VERSION,
        files,
    })
    .unwrap();
    fs::write(payload.join(MANIFEST), &manifest).unwrap();
    fs::write(root.join(LICENSE_ASSET), b"synthetic license text").unwrap();
    fs::write(root.join(CRATE_NOTICES_ASSET), b"synthetic crate notices").unwrap();
    fs::write(
        payload.join(VERSION),
        serde_json::to_vec(&VersionFile {
            version: "0.1.0".to_owned(),
            build_id: hex::encode(Sha256::digest(&manifest)),
            protocol: PROTOCOL,
            stamp: None,
        })
        .unwrap(),
    )
    .unwrap();
    payload
}

fn notices(root: &Path) -> [(&'static str, PathBuf); 2] {
    [
        (LICENSE_ASSET, root.join(LICENSE_ASSET)),
        (CRATE_NOTICES_ASSET, root.join(CRATE_NOTICES_ASSET)),
    ]
}

#[test]
fn all_platform_assets_match_payload_and_sums() {
    let root = tempfile::tempdir().unwrap();
    let payload = asset_fixture(root.path());
    let output = root.path().join("assets");
    split_assets(&payload, &output, &notices(root.path())).unwrap();
    let expected: BTreeSet<String> = [
        "minicode-host-darwin-arm64",
        "Info.plist-darwin-arm64",
        "CodeResources-darwin-arm64",
        "minicode-host-linux-x64",
        "minicode-host-linux-arm64",
        MANIFEST,
        VERSION,
        LICENSE_ASSET,
        CRATE_NOTICES_ASSET,
        "SHA256SUMS",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(
        fs::read_dir(&output)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<BTreeSet<_>>(),
        expected
    );
    for target in ["darwin-arm64", "linux-x64", "linux-arm64"] {
        for file in target_file_names(target) {
            assert_eq!(
                fs::read(output.join(format!("{file}-{target}"))).unwrap(),
                fs::read(payload.join(target).join(file)).unwrap()
            );
        }
    }
    for name in [MANIFEST, VERSION] {
        assert_eq!(
            fs::read(output.join(name)).unwrap(),
            fs::read(payload.join(name)).unwrap()
        );
    }
    assert_eq!(
        fs::read(output.join(LICENSE_ASSET)).unwrap(),
        b"synthetic license text"
    );
    assert_eq!(
        fs::read(output.join(CRATE_NOTICES_ASSET)).unwrap(),
        b"synthetic crate notices"
    );
    let sums = fs::read_to_string(output.join("SHA256SUMS")).unwrap();
    let mut listed = BTreeSet::new();
    for line in sums.lines() {
        let (digest, name) = line.split_once("  ").unwrap();
        assert!(listed.insert(name.to_owned()));
        assert_eq!(
            digest,
            hex::encode(Sha256::digest(fs::read(output.join(name)).unwrap()))
        );
    }
    assert_eq!(
        listed,
        expected
            .into_iter()
            .filter(|name| name != "SHA256SUMS")
            .collect()
    );
}

#[test]
fn a_stamp_reads_git_s_commit_time_hash_and_dirty_tree() {
    let hash = "0123456789abcdef0123456789abcdef01234567";
    let clean = parse_stamp(&format!("1760000000 {hash}\n"), "").unwrap();
    assert_eq!(
        clean,
        Stamp {
            committed_at: 1_760_000_000,
            commit: hash.to_owned(),
            dirty: false,
        }
    );
    let dirty = parse_stamp(&format!("1760000000 {hash}\n"), " M src/lib.rs\n").unwrap();
    assert!(dirty.dirty);
    for log in [
        "",
        "1760000000",
        &format!("soon {hash}"),
        "1760000000 not-a-hash",
    ] {
        assert!(parse_stamp(log, "").is_err(), "{log:?}");
    }
    let root = tempfile::tempdir().unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Payload test")
            .env("GIT_AUTHOR_EMAIL", "payload@example.invalid")
            .env("GIT_COMMITTER_NAME", "Payload test")
            .env("GIT_COMMITTER_EMAIL", "payload@example.invalid")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(root.path(), &["init", "-q"]);
    let backend = root.path().join("backend");
    let desktop = root.path().join("desktop");
    fs::create_dir(&backend).unwrap();
    fs::create_dir(&desktop).unwrap();
    fs::write(backend.join("source"), "backend B").unwrap();
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-qm", "backend B"]);
    let expected = publish::build_stamp(&backend).unwrap().unwrap();
    for text in ["desktop C", "desktop D"] {
        fs::write(desktop.join("source"), text).unwrap();
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-qm", text]);
        assert_ne!(git(root.path(), &["rev-parse", "HEAD"]), expected.commit);
        assert_eq!(
            publish::build_stamp(&backend).unwrap(),
            Some(expected.clone())
        );
    }
    let shallow = root.path().join("shallow");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            &format!("file://{}", root.path().display()),
            shallow.to_str().unwrap(),
        ],
    );
    assert_eq!(
        publish::build_stamp(&shallow.join("backend")).unwrap(),
        None
    );
    fs::write(backend.join("source"), "dirty backend").unwrap();
    assert!(publish::build_stamp(&backend).unwrap().unwrap().dirty);
}

#[test]
fn asset_hash_mismatch_leaves_no_output() {
    let root = tempfile::tempdir().unwrap();
    let payload = asset_fixture(root.path());
    fs::write(payload.join("linux-x64/minicode-host"), b"different bytes").unwrap();
    let output = root.path().join("assets");
    let error = split_assets(&payload, &output, &notices(root.path())).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("linux-x64/minicode-host: expected size")
    );
    assert!(!output.exists());
}

#[test]
fn assets_without_a_notice_leave_no_output() {
    for asset in [LICENSE_ASSET, CRATE_NOTICES_ASSET] {
        let root = tempfile::tempdir().unwrap();
        let payload = asset_fixture(root.path());
        fs::remove_file(root.path().join(asset)).unwrap();
        let output = root.path().join("assets");
        let error = split_assets(&payload, &output, &notices(root.path())).unwrap_err();
        assert!(
            format!("{error:#}").contains(&format!(
                "the {asset} notice the daemon's release assets carry"
            )),
            "{error:#}"
        );
        assert!(!output.exists());
    }
}

#[test]
fn partial_asset_payload_preserves_full_manifest() {
    let root = tempfile::tempdir().unwrap();
    let payload = asset_fixture(root.path());
    for target in ["linux-x64", "linux-arm64"] {
        fs::remove_file(payload.join(target).join(HOST_FILE)).unwrap();
    }
    let output = root.path().join("assets");
    split_assets(&payload, &output, &notices(root.path())).unwrap();
    assert_eq!(
        fs::read_dir(&output)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<BTreeSet<_>>(),
        [
            "minicode-host-darwin-arm64",
            "Info.plist-darwin-arm64",
            "CodeResources-darwin-arm64",
            MANIFEST,
            VERSION,
            LICENSE_ASSET,
            CRATE_NOTICES_ASSET,
            "SHA256SUMS"
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    );
    assert_eq!(
        fs::read(output.join(MANIFEST)).unwrap(),
        fs::read(payload.join(MANIFEST)).unwrap()
    );
}

#[test]
fn partial_payload_checks_present_binaries_and_requires_selected_targets() {
    let root = tempfile::tempdir().unwrap();
    let native = native_target().unwrap();
    if native.os != Os::Darwin {
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let folder = root.path().join(native.name);
    bundle::package(
        native.name,
        &std::env::current_exe().unwrap(),
        None,
        scratch.path(),
        &folder,
    )
    .unwrap();
    let binary = folder.join(HOST_FILE);
    let mut files = BTreeMap::new();
    for target in TARGETS {
        for file in target_file_names(target.name) {
            let bytes = fs::read(folder.join(file)).unwrap();
            files.insert(
                format!("{}/{file}", target.name),
                FileEntry {
                    sha256: hex::encode(Sha256::digest(&bytes)),
                    size: bytes.len() as u64,
                    mode: file_mode(file),
                },
            );
        }
    }
    let manifest = serde_json::to_vec(&Manifest {
        version: MANIFEST_VERSION,
        files,
    })
    .unwrap();
    fs::write(root.path().join(MANIFEST), &manifest).unwrap();
    fs::write(
        root.path().join(VERSION),
        serde_json::to_vec(&VersionFile {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            build_id: hex::encode(Sha256::digest(&manifest)),
            protocol: PROTOCOL,
            stamp: None,
        })
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        verify(root.path(), &[native]).unwrap().targets,
        vec![native]
    );
    let absent = TARGETS
        .into_iter()
        .find(|target| *target != native)
        .unwrap();
    let error = verify(root.path(), &[native, absent]).err().unwrap();
    assert!(error.to_string().contains("is listed but missing"));
    fs::write(&binary, b"corrupt native binary").unwrap();
    assert!(verify(root.path(), &[native]).is_err());
}

#[test]
fn layout_files_are_each_targets_own() {
    let root = tempfile::tempdir().unwrap();
    let payload = asset_fixture(root.path());
    assert_eq!(
        layout_files(&payload).unwrap(),
        [
            "darwin-arm64/CodeResources",
            "darwin-arm64/Info.plist",
            "darwin-arm64/minicode-host",
            "linux-arm64/minicode-host",
            "linux-x64/minicode-host",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    );
    fs::write(payload.join("linux-x64/Info.plist"), b"stray").unwrap();
    let error = layout_files(&payload).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("isn't part of the payload layout"),
        "{error}"
    );
}
