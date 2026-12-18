use super::*;

#[test]
fn any_notarization_variable_refuses_naming_it_but_never_its_value() {
    for name in NOTARIZATION_ENV {
        let refused = refuse_notarization(|candidate| candidate == name).expect_err(name);
        assert!(refused.contains(name), "{refused}");
    }
    assert_eq!(refuse_notarization(|_| false), Ok(()));
}

#[test]
fn the_arguments_need_every_required_flag_and_refuse_unknown_ones() {
    let args = |list: &[&str]| parse(list.iter().map(|arg| (*arg).to_owned()));
    let parsed = args(&[
        "--app",
        "minibot",
        "--identity",
        "preview",
        "--target",
        "darwin-arm64",
        "--payload",
        "/p",
        "--out",
        "/o",
    ])
    .expect("the arguments");
    assert_eq!(
        (parsed.app, parsed.identity, parsed.target),
        (App::Minibot, Identity::Preview, Target::DarwinArm64)
    );
    assert!(args(&["--app", "minicode"]).is_err());
    assert!(args(&["--sign", "x"]).is_err());
}

#[test]
fn a_payload_from_another_or_a_dirty_backend_revision_is_refused() {
    let dir = tempfile::tempdir().expect("a payload");
    let payload = dir.path();
    std::fs::create_dir_all(payload.join("darwin-arm64")).expect("the target folder");
    std::fs::write(payload.join("darwin-arm64/minicode-host"), "").expect("a host");
    std::fs::write(payload.join("manifest.json"), "{}").expect("a manifest");
    let version = |commit: &str, dirty: bool| {
        std::fs::write(
            payload.join("version.json"),
            format!(
                "{{\"buildId\":\"b\",\"stamp\":{{\"commit\":\"{commit}\",\"dirty\":{dirty}}}}}"
            ),
        )
        .expect("a version");
    };
    version("66e32caf0000", false);
    assert_eq!(
        check_payload(payload, Target::DarwinArm64, Some("66e32caf")),
        Ok("b".to_owned())
    );
    assert!(check_payload(payload, Target::DarwinArm64, Some("12345678")).is_err());
    version("66e32caf0000", true);
    assert!(check_payload(payload, Target::DarwinArm64, Some("66e32caf")).is_err());
    assert!(check_payload(payload, Target::LinuxX64, None).is_err());
    std::fs::write(payload.join("version.json"), "{\"buildId\":\"local\"}")
        .expect("a stampless local payload");
    assert_eq!(
        check_payload(payload, Target::DarwinArm64, None),
        Ok("local".to_owned())
    );
    assert!(check_payload(payload, Target::DarwinArm64, Some("66e32caf")).is_err());
}

#[test]
fn the_packager_builds_the_binary_for_the_identity_it_packages() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("a fake cargo");
    let record = dir.path().join("record");
    let cargo = dir.path().join("cargo");
    std::fs::write(
        &cargo,
        format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$MINICODE_PRODUCT\" \"$*\" >> '{}'\n",
            record.display()
        ),
    )
    .expect("the script");
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).expect("executable");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (app, identity) in [
        (App::Minicode, Identity::Release),
        (App::Minibot, Identity::Preview),
    ] {
        let descriptor =
            Descriptor::read(&repo, app, identity, Platform::MacOs).expect("the descriptor");
        build_binary(cargo.as_os_str(), &repo, app, &descriptor).expect("the build");
    }
    assert_eq!(
        std::fs::read_to_string(&record).expect("the record"),
        "Minicode|build --release --locked --bin minicode-native\nMini Native|build --release --locked --bin minibot-native\n"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn assert_carries_every_notice(repo: &Path, resources: &Path) {
    for notice in notices::NOTICES {
        let packaged = resources.join(notices::NOTICE_FOLDER).join(notice);
        assert_eq!(
            std::fs::read(&packaged)
                .unwrap_or_else(|error| panic!("{}: {error}", packaged.display())),
            std::fs::read(repo.join(notice)).expect("the source notice"),
            "{notice}"
        );
    }
}

#[cfg(target_os = "macos")]
fn tree(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("a folder") {
            let path = entry.expect("an entry").path();
            let relative = path
                .strip_prefix(root)
                .expect("inside the bundle")
                .display()
                .to_string();
            if path.is_dir()
                && !relative.ends_with("host-payload")
                && !relative.ends_with(notices::NOTICE_FOLDER)
            {
                walk(&path, root, found);
            }
            found.push(relative);
        }
    }
    let mut found = Vec::new();
    walk(root, root, &mut found);
    found.sort();
    found
}

#[cfg(target_os = "macos")]
#[test]
fn every_bundle_has_the_react_archive_layout_except_its_executable() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let work = tempfile::tempdir().expect("a work folder");
    let payload = work.path().join("payload");
    std::fs::create_dir_all(payload.join("darwin-arm64")).expect("the payload");
    std::fs::write(payload.join("darwin-arm64/minicode-host"), "synthetic").expect("a host");
    std::fs::write(
        payload.join("manifest.json"),
        "{\"version\":1,\"files\":{\"darwin-arm64/minicode-host\":{}}}",
    )
    .expect("a manifest");
    let binary = work.path().join("binary");
    std::fs::write(&binary, "synthetic").expect("a binary");
    for (app, identity) in [
        (App::Minicode, Identity::Preview),
        (App::Minicode, Identity::Release),
        (App::Minibot, Identity::Preview),
        (App::Minibot, Identity::Release),
    ] {
        let descriptor =
            Descriptor::read(&repo, app, identity, Platform::MacOs).expect("the descriptor");
        let out = work.path().join(format!("{app:?}-{identity:?}"));
        std::fs::create_dir_all(&out).expect("the out folder");
        let bundles =
            package_macos(&repo, &descriptor, &payload, &out, &binary, None).expect("the bundle");
        let [bundle] = bundles.as_slice() else {
            panic!("one bundle, not {bundles:?}");
        };
        assert!(bundle.ends_with(format!("{}.app", descriptor.product_name)));
        assert_eq!(
            tree(bundle),
            [
                "Contents".to_owned(),
                "Contents/Info.plist".to_owned(),
                "Contents/MacOS".to_owned(),
                format!("Contents/MacOS/{}", descriptor.executable),
                "Contents/Resources".to_owned(),
                "Contents/Resources/Assets.car".to_owned(),
                "Contents/Resources/host-payload".to_owned(),
                "Contents/Resources/icon.icns".to_owned(),
                "Contents/Resources/licenses".to_owned(),
            ],
            "{app:?} {identity:?}"
        );
        assert_carries_every_notice(&repo, &bundle.join("Contents/Resources"));
        let host = minicode_connection::payload::bundled_host(
            &bundle.join("Contents/MacOS").join(&descriptor.executable),
            &descriptor.product_name,
            &minicode_connection::payload::Env {
                host_bin: None,
                appdir: None,
                root: work.path().to_owned(),
            },
        );
        assert_eq!(
            host,
            Ok(bundle.join("Contents/Resources/host-payload/darwin-arm64/minicode-host")),
            "{app:?} {identity:?}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_deb_and_rpm_carry_the_payload_under_usr_lib_the_desktop_entry_and_the_audited_libraries() {
    let target = if cfg!(target_arch = "aarch64") {
        Target::LinuxArm64
    } else {
        Target::LinuxX64
    };
    let dir = tempfile::tempdir().expect("a work folder");
    let payload = dir.path().join("host-payload");
    let host = payload.join(target.payload_name());
    std::fs::create_dir_all(&host).expect("the target folder");
    std::fs::write(host.join("minicode-host"), "host").expect("a host");
    std::fs::write(payload.join("manifest.json"), "{}").expect("a manifest");
    let binary = dir.path().join("built");
    std::fs::write(&binary, "\0libxcb.so.1\0libvulkan.so.1\0").expect("a binary");
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).expect("the out folder");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let descriptor = Descriptor::read(&repo, App::Minicode, Identity::Preview, Platform::Linux)
        .expect("the preview descriptor");
    let built = package_linux(
        &repo,
        &descriptor,
        &payload,
        &out,
        &binary,
        target,
        &[PackageType::Deb, PackageType::Rpm],
    )
    .expect("the deb and rpm");
    assert_eq!(built.len(), 2, "{built:?}");
    let libraries = Libraries::read().expect("packaging/linux.json");

    let staged = std::fs::read_dir(out.join("bundle/deb"))
        .expect("the deb folder")
        .map(|entry| entry.expect("an entry").path())
        .find(|path| path.is_dir())
        .expect("the staged deb");
    let data = staged.join("data");
    let product = &descriptor.product_name;
    assert_eq!(
        std::fs::read(data.join("usr/bin").join(&descriptor.executable)).expect("the executable"),
        std::fs::read(&binary).expect("the binary")
    );
    let staged_host = data
        .join("usr/lib")
        .join(product)
        .join("host-payload")
        .join(target.payload_name())
        .join("minicode-host");
    assert_eq!(
        std::fs::read_to_string(staged_host).expect("the payload"),
        "host"
    );
    assert_carries_every_notice(&repo, &data.join("usr/lib").join(product));
    let entry = std::fs::read_to_string(
        data.join("usr/share/applications")
            .join(format!("{product}.desktop")),
    )
    .expect("the desktop entry");
    for line in [
        format!("Exec={}", descriptor.executable),
        format!("Icon={}", descriptor.executable),
        format!("Name={product}"),
        "Categories=Development;".to_owned(),
    ] {
        assert!(
            entry.lines().any(|candidate| candidate == line),
            "{line} in {entry}"
        );
    }
    assert!(
        data.join("usr/share/icons/hicolor/128x128/apps")
            .join(format!("{}.png", descriptor.executable))
            .is_file()
    );
    let control = std::fs::read_to_string(staged.join("control/control")).expect("the control");
    let depends = format!("Depends: {}", libraries.deb_depends().join(", "));
    assert!(
        control.lines().any(|line| line == depends),
        "{depends} in {control}"
    );

    let rpm = built
        .iter()
        .find(|path| path.extension() == Some(OsStr::new("rpm")))
        .expect("the rpm");
    let query = |flag: &str| {
        let output = Command::new("rpm")
            .args([flag, "-p"])
            .arg(rpm)
            .output()
            .expect("rpm, which the linux-native image installs");
        assert!(output.status.success(), "rpm {flag}: {output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    };
    let files = query("-ql");
    for notice in notices::NOTICES {
        let packaged = format!("/usr/lib/{product}/{}/{notice}", notices::NOTICE_FOLDER);
        assert!(
            files.lines().any(|line| line == packaged),
            "{packaged} in {files}"
        );
    }
    assert!(
        files.lines().any(|line| line
            == format!(
                "/usr/lib/{product}/host-payload/{}/minicode-host",
                target.payload_name()
            )),
        "{files}"
    );
    let requires = query("-qR");
    for required in libraries.rpm_requires() {
        assert!(
            requires.lines().any(|line| line.trim() == required),
            "{required} in {requires}"
        );
    }
}

#[test]
fn the_inventory_lists_exactly_the_notices_every_package_carries() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let inventory =
        std::fs::read_to_string(repo.join("THIRD_PARTY_NOTICES.md")).expect("the inventory");
    let section = inventory
        .split("\n## ")
        .find(|section| section.starts_with("Included in the apps"))
        .expect("an Included in the apps section");
    let mut listed: Vec<&str> = section
        .split("](")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .filter(|target| !target.starts_with("https://"))
        .chain(["THIRD_PARTY_NOTICES.md"])
        .collect();
    listed.sort_unstable();
    let mut packaged = notices::NOTICES.to_vec();
    packaged.sort_unstable();
    assert_eq!(listed, packaged);
    notices::notice_resources(&repo).expect("every listed notice exists");
}
