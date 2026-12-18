use std::path::{Path, PathBuf};

use super::*;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(app: App, identity: Identity) -> Descriptor {
    Descriptor::read(&repo(), app, identity, Platform::MacOs).expect("the descriptor")
}

fn identity(descriptor: &Descriptor) -> (&str, &str, &str) {
    (
        &descriptor.product_name,
        &descriptor.bundle_id,
        &descriptor.executable,
    )
}

fn plist_string<'a>(descriptor: &'a Descriptor, key: &str) -> Option<&'a str> {
    descriptor.info_plist.get(key)?.as_string()
}

#[test]
fn each_app_and_identity_carries_the_planned_name_id_and_executable() {
    for (app, kind, expected) in [
        (
            App::Minicode,
            Identity::Preview,
            (
                "Minicode Native",
                "com.minicode.desktop.native",
                "minicode-native",
            ),
        ),
        (
            App::Minicode,
            Identity::Release,
            ("Minicode", "com.minicode.desktop", "minicode"),
        ),
        (
            App::Minibot,
            Identity::Preview,
            (
                "Mini Native",
                "com.mikeben.minibot.desktop.native",
                "minibot-native",
            ),
        ),
        (
            App::Minibot,
            Identity::Release,
            ("Mini", "com.mikeben.minibot.desktop", "minibot-desktop"),
        ),
    ] {
        let descriptor = read(app, kind);
        assert_eq!(identity(&descriptor), expected, "{app:?} {kind:?}");
        assert_eq!(
            descriptor.payload_target, "host-payload",
            "{app:?} {kind:?}"
        );
    }
}

#[test]
fn the_generated_plist_carries_the_identity_and_keeps_the_react_usage_descriptions() {
    for (app, kind) in [
        (App::Minicode, Identity::Preview),
        (App::Minicode, Identity::Release),
        (App::Minibot, Identity::Preview),
        (App::Minibot, Identity::Release),
    ] {
        let descriptor = read(app, kind);
        for (key, value) in [
            ("CFBundleIdentifier", &descriptor.bundle_id),
            ("CFBundleDisplayName", &descriptor.product_name),
            ("CFBundleName", &descriptor.product_name),
            ("CFBundleExecutable", &descriptor.executable),
            ("CFBundleShortVersionString", &descriptor.version),
            ("CFBundleVersion", &descriptor.version),
        ] {
            assert_eq!(
                plist_string(&descriptor, key),
                Some(value.as_str()),
                "{app:?} {kind:?} {key}"
            );
        }
    }
    let minicode = read(App::Minicode, Identity::Preview);
    for key in [
        "NSDesktopFolderUsageDescription",
        "NSDocumentsFolderUsageDescription",
        "NSDownloadsFolderUsageDescription",
    ] {
        assert!(
            plist_string(&minicode, key).is_some_and(|text| text.starts_with("Minicode opens")),
            "{key}"
        );
    }
    assert_eq!(plist_string(&minicode, "CFBundleIconName"), Some("AppIcon"));
}

#[test]
fn no_release_identity_leaks_into_a_preview_bundle() {
    for app in [App::Minicode, App::Minibot] {
        let release = read(app, Identity::Release);
        let preview = read(app, Identity::Preview);
        let leaked: Vec<_> = preview
            .info_plist
            .iter()
            .filter(|(_, value)| {
                value.as_string().is_some_and(|text| {
                    text == release.bundle_id
                        || text == release.product_name
                        || text == release.executable
                })
            })
            .map(|(key, _)| key.clone())
            .collect();
        assert_eq!(leaked, Vec::<String>::new(), "{app:?}");
    }
}

#[test]
fn icons_resources_and_entitlements_come_from_the_native_descriptor() {
    let minicode = read(App::Minicode, Identity::Preview);
    assert!(
        minicode.icons.iter().all(|icon| icon.is_file()),
        "{:?}",
        minicode.icons
    );
    assert!(
        minicode
            .icons
            .iter()
            .any(|icon| icon.ends_with("icons/icon.icns"))
    );
    assert_eq!(
        minicode
            .resources
            .iter()
            .map(|(source, target)| (source.is_file(), target.as_str()))
            .collect::<Vec<_>>(),
        [(true, "Assets.car")]
    );
    assert!(
        minicode
            .entitlements
            .as_ref()
            .is_some_and(|path| path.ends_with("Entitlements.plist") && path.is_file())
    );
    let minibot = read(App::Minibot, Identity::Preview);
    assert!(
        minibot.icons.iter().all(|icon| icon.is_file()),
        "{:?}",
        minibot.icons
    );
    assert!(
        minibot
            .icons
            .iter()
            .any(|icon| icon.ends_with("icons/Assets.car"))
    );
    assert_eq!(minibot.entitlements, None);
}

#[test]
fn an_unknown_app_or_identity_is_refused() {
    assert!(App::parse("monocode").is_err());
    assert!(Identity::parse("stable").is_err());
}

#[test]
fn linux_applies_only_its_descriptor_overrides() {
    let read_on = |platform| {
        Descriptor::read(&repo(), App::Minicode, Identity::Preview, platform)
            .expect("the descriptor")
    };
    let mac = read_on(Platform::MacOs);
    let linux = read_on(Platform::Linux);
    assert!(
        mac.resources.values().any(|target| target == "Assets.car"),
        "{:?}",
        mac.resources
    );
    assert!(linux.resources.is_empty(), "{:?}", linux.resources);
    assert_eq!(linux.category.as_deref(), Some("DeveloperTool"));
    assert_eq!(identity(&linux), identity(&mac));
}

#[test]
fn unknown_descriptor_fields_and_missing_assets_fail_with_their_paths() {
    let scratch = tempfile::tempdir().expect("a synthetic repository");
    let base = scratch.path().join("desktop/packaging/apps/minicode");
    std::fs::create_dir_all(&base).expect("descriptor directory");
    let mut value: serde_json::Value =
        read_json(&repo().join("desktop/packaging/apps/minicode/app.json"))
            .expect("source descriptor");
    value["typo"] = true.into();
    std::fs::write(base.join("app.json"), value.to_string()).expect("descriptor");
    let error = Descriptor::read(
        scratch.path(),
        App::Minicode,
        Identity::Release,
        Platform::MacOs,
    )
    .expect_err("unknown field");
    assert!(error.contains("typo"), "{error}");
    value.as_object_mut().expect("object").remove("typo");
    value["icons"] = serde_json::json!(["missing.png"]);
    std::fs::write(base.join("app.json"), value.to_string()).expect("descriptor");
    let error = Descriptor::read(
        scratch.path(),
        App::Minicode,
        Identity::Release,
        Platform::MacOs,
    )
    .expect_err("missing asset");
    assert!(error.contains("missing.png"), "{error}");
}
