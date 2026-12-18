use super::*;
use gpui::{AppContext, TestAppContext};

#[gpui::test]
fn a_repeated_failure_replaces_its_reason_without_stacking_a_duplicate(cx: &mut TestAppContext) {
    let notices = cx.new(|_| Actions::default());
    notices.update(cx, |notices, cx| {
        let notice = |key: &str, reason: &str| ActionNotice {
            key: key.into(),
            title: "Couldn’t reveal".into(),
            name: "file.rs".into(),
            reason: reason.into(),
            path: None,
            action: None,
        };
        notices.show(notice("first", "Not found"), cx);
        notices.show(notice("second", "Read-only folder"), cx);
        notices.show(notice("first", "Permission denied"), cx);
        assert_eq!(
            notices
                .entries
                .iter()
                .map(|notice| notice.key.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert_eq!(notices.entries[0].reason, "Permission denied");
        notices.dismiss("first", cx);
        assert_eq!(notices.entries.len(), 1);
        assert_eq!(notices.entries[0].key, "second");
    });
}
