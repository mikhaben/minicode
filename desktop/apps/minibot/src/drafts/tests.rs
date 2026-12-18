use super::*;
use crate::draft_files::DraftFile;

fn key(session: &str) -> DraftKey {
    DraftKey {
        environment: "atlas".into(),
        session: session.into(),
    }
}

#[test]
fn each_conversation_keeps_its_own_draft() {
    let mut drafts = Drafts::default();
    drafts.set(&key("home"), "for home".into());
    drafts.set(&key("side"), "for side".into());
    assert_eq!(drafts.text(&key("home")), "for home");
    assert_eq!(drafts.text(&key("side")), "for side");
    assert_eq!(drafts.text(&key("other")), "");
}

#[test]
fn an_accepted_send_empties_a_draft_left_as_it_was_sent() {
    let mut drafts = Drafts::default();
    drafts.set(&key("home"), "hello".into());
    drafts.submit(
        &key("home"),
        "c1".into(),
        drafts.revision(&key("home")),
        Vec::new(),
    );
    assert_eq!(drafts.accepted("c1"), Some(key("home")));
    assert_eq!(drafts.text(&key("home")), "");
}

#[test]
fn an_accepted_send_keeps_a_draft_edited_after_submitting() {
    let mut drafts = Drafts::default();
    drafts.set(&key("home"), "hello".into());
    drafts.submit(
        &key("home"),
        "c1".into(),
        drafts.revision(&key("home")),
        Vec::new(),
    );
    drafts.set(&key("home"), "hello and more".into());
    assert_eq!(drafts.accepted("c1"), None);
    assert_eq!(drafts.text(&key("home")), "hello and more");
}

#[test]
fn another_commands_acceptance_leaves_the_draft() {
    let mut drafts = Drafts::default();
    drafts.set(&key("home"), "hello".into());
    drafts.submit(
        &key("home"),
        "c1".into(),
        drafts.revision(&key("home")),
        Vec::new(),
    );
    assert_eq!(drafts.accepted("c0"), None);
    assert_eq!(drafts.text(&key("home")), "hello");
    assert_eq!(drafts.accepted("c1"), Some(key("home")));
    assert_eq!(drafts.text(&key("home")), "");
}
fn file_at(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("a synthetic file");
    path
}

#[test]
fn an_accepted_send_takes_its_files_and_an_edited_draft_keeps_files_added_since() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let sent = DraftFile::from_path(&file_at(&dir, "a.txt", b"a")).expect("a file");
    let later = DraftFile::from_path(&file_at(&dir, "b.txt", b"b")).expect("a file");
    let mut drafts = Drafts::default();
    drafts.set(&key("home"), "hello".into());
    drafts.set_files(&key("home"), vec![sent.clone()]);
    drafts.submit(
        &key("home"),
        "c1".into(),
        drafts.revision(&key("home")),
        vec![sent.id.clone()],
    );
    drafts.set_files(&key("home"), vec![sent, later]);
    assert_eq!(drafts.accepted("c1"), None, "the edited text stays");
    let left: Vec<&str> = drafts
        .files(&key("home"))
        .iter()
        .map(|file| file.name.as_str())
        .collect();
    assert_eq!(left, ["b.txt"]);
    assert_eq!(drafts.text(&key("home")), "hello");
}
