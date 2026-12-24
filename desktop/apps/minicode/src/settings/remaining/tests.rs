use super::local::{Local, NOTES, SUPPRESS_ASYNC_ASK_NOTICES};
use crate::settings::runtime::{SettingsRuntime, init};
use gpui::TestAppContext;

#[test]
fn suppress_async_ask_notices_defaults_off_and_rejects_malformed_values() {
    let root = tempfile::tempdir().expect("isolated settings");
    let store = std::rc::Rc::new(std::cell::RefCell::new(
        crate::device::DeviceSettings::load(root.path()),
    ));
    assert!(!Local::load(&store).suppress_async_ask_notices);
    for value in ["", "unknown", "0", "false", "1", "true"] {
        store
            .borrow_mut()
            .set(SUPPRESS_ASYNC_ASK_NOTICES, value)
            .expect("synthetic async ask suppression flag");
        assert_eq!(
            Local::load(&store).suppress_async_ask_notices,
            matches!(value, "1" | "true"),
            "{value:?}"
        );
    }
}

#[gpui::test]
fn suppress_async_ask_notices_persists_through_local_write(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated settings");
    cx.update(|cx| init(root.path(), cx));
    assert!(!cx.read(|cx| cx.global::<Local>().suppress_async_ask_notices));
    let store = cx.read(|cx| cx.global::<SettingsRuntime>().store.clone());
    cx.update(|cx| Local::write(&store, SUPPRESS_ASYNC_ASK_NOTICES, "1", cx).expect("saved flag"));
    assert!(cx.read(|cx| cx.global::<Local>().suppress_async_ask_notices));
    let reloaded = crate::device::DeviceSettings::load(&root.path().join("preferences"));
    assert_eq!(reloaded.get(SUPPRESS_ASYNC_ASK_NOTICES), Some("1"));
}

#[test]
fn malformed_local_flags_are_false_but_absent_flags_keep_the_default() {
    let root = tempfile::tempdir().expect("isolated settings");
    let store = std::rc::Rc::new(std::cell::RefCell::new(
        crate::device::DeviceSettings::load(root.path()),
    ));
    assert!(Local::load(&store).notes);
    for value in ["", "unknown", "0", "false", "1", "true"] {
        store
            .borrow_mut()
            .set(NOTES, value)
            .expect("synthetic flag");
        assert_eq!(
            Local::load(&store).notes,
            matches!(value, "1" | "true"),
            "{value:?}"
        );
    }
}

#[gpui::test]
fn notes_visibility_changes_only_after_the_device_preference_was_saved(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated settings");
    cx.update(|cx| init(root.path(), cx));
    let store = cx.read(|cx| cx.global::<SettingsRuntime>().store.clone());
    cx.update(|cx| Local::write(&store, NOTES, "0", cx).expect("saved flag"));
    assert!(!cx.read(|cx| cx.global::<Local>().notes));
    assert_eq!(store.borrow().get(NOTES), Some("0"));
    let again = crate::device::DeviceSettings::load(&root.path().join("preferences"));
    assert_eq!(again.get(NOTES), Some("0"));
}

#[gpui::test]
fn a_refused_device_write_does_not_pretend_the_toggle_was_saved(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated settings");
    cx.update(|cx| init(root.path(), cx));
    let blocked = root.path().join("not-a-folder");
    std::fs::write(&blocked, "synthetic obstruction").expect("block settings directory");
    let store = std::rc::Rc::new(std::cell::RefCell::new(
        crate::device::DeviceSettings::load(&blocked),
    ));
    let before = cx.read(|cx| cx.global::<Local>().clone());
    let failure = cx.update(|cx| Local::write(&store, NOTES, "0", cx));
    assert!(failure.is_err());
    assert_eq!(cx.read(|cx| cx.global::<Local>().clone()), before);
    assert_eq!(store.borrow().get(NOTES), None);
}

#[test]
fn local_controls_read_the_react_flags_and_keep_follow_up_and_undo_separate() {
    let root = tempfile::tempdir().expect("isolated settings");
    let mut store = crate::device::DeviceSettings::load(root.path());
    store.set(NOTES, "false").expect("note flag");
    store
        .set(crate::device::FOLLOW_UP, "queue")
        .expect("follow up");
    store.set(crate::device::UNDO_SEND, "0").expect("undo send");
    let store = std::rc::Rc::new(std::cell::RefCell::new(store));
    let prefs = Local::load(&store);
    assert!(!prefs.notes);
    assert_eq!(prefs.follow_up, "queue");
    assert!(!prefs.undo_send);
}
