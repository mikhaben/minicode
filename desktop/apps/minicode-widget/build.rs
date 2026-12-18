#![allow(
    clippy::print_stdout,
    reason = "Cargo reads linker instructions from build script stdout"
)]

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn xcrun(args: &[&str]) -> PathBuf {
    let output = Command::new("xcrun")
        .args(args)
        .output()
        .expect("run xcrun");
    assert!(
        output.status.success(),
        "xcrun {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    PathBuf::from(String::from_utf8(output.stdout).expect("Xcode path").trim())
}

fn main() {
    println!("cargo:rerun-if-changed=swift");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    println!("cargo:rerun-if-env-changed=SDKROOT");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build directory"));
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("Cargo target architecture");
    let arch = if arch == "aarch64" { "arm64" } else { &arch };
    let compiler = xcrun(&["--find", "swiftc"]);
    let sdk = xcrun(&["--sdk", "macosx", "--show-sdk-path"]);
    let libraries = compiler
        .parent()
        .expect("Swift compiler directory")
        .join("../lib/swift/macosx");
    let mut sources: Vec<_> = std::fs::read_dir("swift")
        .expect("widget Swift sources")
        .map(|entry| entry.expect("Swift source entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "swift"))
        .collect();
    sources.sort();
    let mut swift = Command::new(compiler);
    swift
        .args([
            "-swift-version",
            "6",
            "-parse-as-library",
            "-module-name",
            "WidgetNotch",
            "-emit-library",
            "-static",
            "-target",
            &format!("{arch}-apple-macosx14.0"),
            "-sdk",
        ])
        .arg(&sdk)
        .arg("-o")
        .arg(out.join("libWidgetNotch.a"))
        .args(sources);
    if env::var("PROFILE").as_deref() == Ok("release") {
        swift.args(["-O", "-whole-module-optimization"]);
    }
    assert!(
        swift.status().expect("run swiftc").success(),
        "Swift widget compilation failed"
    );
    for path in [out, sdk.join("usr/lib/swift"), libraries] {
        println!("cargo:rustc-link-search=native={}", path.display());
    }
    println!("cargo:rustc-link-lib=static=WidgetNotch");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}
