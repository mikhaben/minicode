use std::path::Path;

use minicode_harness::api::Harness;

fn registered() -> Vec<Box<dyn Harness>> {
    vec![
        super::claude::harness(),
        super::codex::harness(),
        super::opencode::harness(),
        super::pi::harness(),
        super::antigravity::harness(),
    ]
}

#[test]
fn every_registered_descriptor_matches_its_snapshot() {
    for harness in registered() {
        let descriptor = harness.descriptor();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("descriptors")
            .join(format!("{}.txt", descriptor.id.as_str()));
        let rendered = format!("{descriptor:#?}\n");
        match std::fs::read_to_string(&path) {
            Ok(snapshot) => assert_eq!(rendered, snapshot, "{}", path.display()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                assert!(
                    std::env::var_os("MINICODE_UPDATE_GOLDENS").is_some_and(|value| value == "1"),
                    "{} is missing; MINICODE_UPDATE_GOLDENS=1 records it",
                    path.display()
                );
                std::fs::create_dir_all(path.parent().expect("folder")).expect("snapshot folder");
                std::fs::write(&path, rendered).expect("record snapshot");
            }
            Err(error) => panic!("{}: {error}", path.display()),
        }
    }
}
