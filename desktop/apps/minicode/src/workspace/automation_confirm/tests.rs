use super::*;

fn delivering(id: &str, target: &str, title: &str, enabled: bool) -> Delivering {
    Delivering {
        id: id.to_owned(),
        name: format!("Job {id}"),
        enabled,
        target: target.to_owned(),
        title: title.to_owned(),
        row: None,
    }
}

#[test]
fn e1_archiving_one_session_names_the_automations_it_pauses() {
    let (a, b) = (
        delivering("a", "t1", "Release prep", true),
        delivering("b", "t1", "Release prep", true),
    );
    let words = confirm_words(Bulk::Archive, &["t1".to_owned()], 0, false, &[a, b]);
    assert_eq!(words.title, "Archive this session?");
    assert!(
        words.body.ends_with(
            "2 automations deliver runs into this session. Archiving pauses them until they have a new place for runs; restoring the session won\u{2019}t resume them."
        ),
        "{}",
        words.body
    );
}

#[test]
fn e1_deleting_a_parent_names_a_sub_sessions_target_and_counts_only_running_ones() {
    let (live, paused) = (
        delivering("a", "child", "Child work", true),
        delivering("b", "child", "Child work", false),
    );
    let words = confirm_words(
        Bulk::Delete,
        &["parent".to_owned()],
        1,
        false,
        &[live, paused],
    );
    assert_eq!(words.title, "Delete this session and its 1 sub-session?");
    assert!(
        words.body.ends_with(
            "2 automations deliver runs into Child work, one of its sub-sessions. Deleting pauses the one still running until it has a new place for runs."
        ),
        "{}",
        words.body
    );
}

#[test]
fn e1_a_selection_names_every_target() {
    let (a, b) = (
        delivering("a", "t1", "Release prep", false),
        delivering("b", "t2", "Changelog", false),
    );
    let words = confirm_words(
        Bulk::Archive,
        &["t1".to_owned(), "t2".to_owned()],
        0,
        true,
        &[a, b],
    );
    assert_eq!(words.title, "Archive 2 sessions?");
    assert!(
        words
            .body
            .ends_with("into Release prep and Changelog. They\u{2019}re already paused."),
        "{}",
        words.body
    );
}
