use super::*;
use minicode_ui::draft_files::Bytes;
use std::sync::Arc;

#[gpui::test]
fn an_empty_authoritative_delivery_does_not_restore_unsent_files(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    host.update(cx, |host, cx| {
        host.composer.update(cx, |composer, cx| {
            composer.set_text("Keep the text", cx);
            composer.add(
                vec![DraftFile::new(
                    Bytes::Held(Arc::new(b"local bytes".to_vec())),
                    "draft.txt",
                    Some("text/plain"),
                    11,
                )],
                cx,
            );
            let draft = composer.draft(cx).expect("unsent draft");
            composer.restore_snapshot(draft, &[], cx);
            let restored = composer.draft(cx).expect("reconciled text");
            assert_eq!(restored.text, "Keep the text");
            assert!(
                restored.files.is_empty(),
                "machine attachments remain authoritative"
            );
        })
    });
}
