fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&[
        "host_connect",
        "host_local_info",
        "host_status",
        "host_start",
        "host_stop",
        "host_restart",
        "host_update",
        "peer_list",
        "peer_pair",
        "peer_ticket",
        "peer_disconnect",
        "notification_permission",
        "request_notification_permission",
        "show_notification",
        "backend_notification_take_open",
        "open_notification_settings",
    ]);
    let mut attributes = tauri_build::Attributes::new();
    if cfg!(feature = "shell-smoke") {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let permissions = out.join("shell-smoke-permissions.toml");
        std::fs::write(
            &permissions,
            r#"
[[permission]]
identifier = "allow-shell-smoke-input"
commands.allow = ["shell_smoke_input"]
[[permission]]
identifier = "allow-shell-smoke-complete"
commands.allow = ["shell_smoke_complete"]
"#,
        )
        .unwrap();
        let capabilities = out.join("shell-smoke-capabilities");
        std::fs::create_dir_all(&capabilities).unwrap();
        std::fs::copy(
            "capabilities/default.json",
            capabilities.join("default.json"),
        )
        .unwrap();
        std::fs::write(
            capabilities.join("shell-smoke.json"),
            r#"{
            "identifier": "shell-smoke",
            "windows": ["main"],
            "permissions": ["allow-shell-smoke-input", "allow-shell-smoke-complete"]
        }"#,
        )
        .unwrap();
        println!("cargo:rerun-if-changed=capabilities/default.json");
        attributes = attributes
            .capabilities_path_pattern(Box::leak(
                capabilities
                    .join("*.json")
                    .to_string_lossy()
                    .into_owned()
                    .into_boxed_str(),
            ))
            .app_manifest(manifest.permissions_path_pattern(Box::leak(
                permissions.to_string_lossy().into_owned().into_boxed_str(),
            )));
    } else {
        attributes = attributes.app_manifest(manifest);
    }
    tauri_build::try_build(attributes).expect("could not build Mini peer permissions");
}
