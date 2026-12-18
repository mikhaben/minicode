use std::process::Command;

use minicode_app_client::rules::backend_labels::build_label;
use minicode_release::{app_release, stamp};

#[test]
fn a_build_inside_a_git_checkout_carries_its_commit() {
    let head = Command::new("git")
        .args(["log", "-1", "--format=%H"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("git runs in the checkout");
    let head = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    let release = app_release("0.1.0");
    assert_eq!(release.version.as_deref(), Some("0.1.0"));
    let built = release.stamp.clone().expect("a checkout build is stamped");
    assert_eq!(built.commit, head);
    assert!(built.committed_at > 0);
    let label = build_label(Some(&release), None).expect("a label");
    assert!(
        label.starts_with(&format!("0.1.0 · {}", &head[..7])),
        "{label}"
    );
}

#[test]
fn a_build_outside_git_or_with_a_malformed_commit_has_no_stamp() {
    assert_eq!(stamp("", "", "false"), None);
    assert_eq!(stamp("abc", "1700000000", "false"), None);
    assert_eq!(stamp(&"a".repeat(40), "", "true"), None);
    let dirty = stamp(&"a".repeat(40), "1700000000", "true").expect("well formed");
    assert!(dirty.dirty);
    assert_eq!(dirty.committed_at, 1_700_000_000);
}
