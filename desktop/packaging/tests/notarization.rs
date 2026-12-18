use std::process::Command;

#[test]
fn a_synthetic_apple_id_fails_before_the_bundler_and_never_prints_its_value() {
    let out = tempfile::tempdir().expect("an output folder");
    let target = out.path().join("pack");
    let secret = "synthetic-apple-id-value";
    let run = Command::new(env!("CARGO_BIN_EXE_minicode-package"))
        .args([
            "--app",
            "minicode",
            "--identity",
            "preview",
            "--target",
            "darwin-arm64",
        ])
        .arg("--payload")
        .arg(out.path().join("no-payload"))
        .arg("--out")
        .arg(&target)
        .env("APPLE_ID", secret)
        .output()
        .expect("the packager runs");
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(!run.status.success(), "{printed}");
    assert!(printed.contains("APPLE_ID"), "{printed}");
    assert!(!printed.contains(secret), "{printed}");
    assert!(!target.exists(), "nothing is packaged");
}
