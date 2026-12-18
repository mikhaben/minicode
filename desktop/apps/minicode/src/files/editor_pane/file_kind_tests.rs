use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::TestAppContext;
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
use minicode_syntax::editor::{EditorCategory, EditorLanguage, categories};

fn open<'a>(
    cx: &'a mut TestAppContext,
    fixture: &Fixture,
    name: &str,
    content: Option<&str>,
) -> (Entity<EditorPane>, &'a mut gpui::VisualTestContext) {
    let root = "/Users/demo/code/minicode";
    let path = format!("{root}/{name}");
    if let Some(content) = content {
        fixture.faults().call::<FilesWriteText>(WriteTextParams {
            path: path.clone(),
            content: content.into(),
            expected: None,
        });
    }
    let (pane, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        EditorPane::new(fixture.machine.clone(), path, root.into(), None, window, cx)
    });
    until(cx, "the file read completes", |cx| {
        !matches!(pane.read(cx).load, Load::Loading)
    });
    (pane, cx)
}

#[gpui::test]
fn svg_opens_as_highlighted_xml_and_can_switch_to_its_image(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let source = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"12\" height=\"8\"><rect width=\"12\" height=\"8\"/></svg>";
    let (pane, cx) = open(cx, &fixture, "icon.svg", Some(source));
    assert_eq!(pane.read_with(cx, |pane, _| pane.mode()), ViewMode::Source);
    let editor = pane.read_with(cx, |pane, _| pane.editor().cloned().expect("XML editor"));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.model().text()),
        source
    );
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.language()),
        Some(EditorLanguage::Xml)
    );
    assert!(
        categories(EditorLanguage::Xml, source)
            .iter()
            .any(|(range, category)| {
                &source[range.clone()] == "svg" && *category == EditorCategory::Type
            })
    );
    pane.update(cx, |pane, cx| pane.set_mode(ViewMode::Preview, cx));
    let preview = pane.read_with(cx, |pane, _| pane.preview().cloned().expect("SVG preview"));
    until(cx, "the SVG is decoded", |cx| {
        preview.read(cx).image().is_some()
    });
    assert!(preview.read_with(cx, |preview, _| preview.image().expect("decoded").is_ok()));
    pane.update(cx, |pane, cx| pane.set_mode(ViewMode::Source, cx));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.model().text()),
        source
    );
}

#[gpui::test]
fn unknown_extension_and_extensionless_text_remain_editable(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    for name in ["notes.unregistered", "LICENSE", ".customrc", "Makefile"] {
        let (pane, cx) = open(cx, &fixture, name, Some("plain text\n"));
        let editor = pane.read_with(cx, |pane, _| {
            pane.editor().cloned().expect("plain text editor")
        });
        assert_eq!(
            editor.read_with(cx, |editor, _| editor.model().text()),
            "plain text\n"
        );
        assert!(pane.read_with(cx, |pane, _| pane.preview_kind().is_none()));
    }
}

#[gpui::test]
fn binary_file_reports_its_byte_count_instead_of_an_empty_editor(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (pane, cx) = open(cx, &fixture, "assets/archive.bin", None);
    assert_eq!(
        pane.read_with(cx, |pane, _| pane.failure().map(str::to_owned)),
        Some("Binary file, 4 bytes".into())
    );
    assert!(pane.read_with(cx, |pane, _| pane.editor().is_none()
        && pane.saver().is_none()));
}

#[gpui::test]
fn unreadable_file_size_failure_preserves_the_original_read_error(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.faults().send(serde_json::json!({
        "action": "fail", "method": "files.inspect", "times": 1,
        "error": { "code": "forbidden", "message": "Inspection denied", "retryable": false, "uncertain": false }
    }));
    let (pane, cx) = open(cx, &fixture, "assets/archive.bin", None);
    let failure = pane.read_with(cx, |pane, _| {
        pane.failure().expect("read failure").to_owned()
    });
    assert!(failure.contains("File contains binary data"), "{failure}");
    assert!(
        failure.contains("Couldn’t read file size: Inspection denied"),
        "{failure}"
    );
}

#[gpui::test]
fn an_unsupported_text_encoding_is_not_mislabeled_as_binary(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.faults().send(serde_json::json!({
        "action": "fail", "method": "files.readText", "times": 1,
        "error": { "code": "bad_request", "reason": "not_utf8", "message": "File is not valid UTF-8.", "retryable": false, "uncertain": false }
    }));
    let (pane, cx) = open(cx, &fixture, "encoded.txt", Some("1234"));
    assert_eq!(
        pane.read_with(cx, |pane, _| pane.failure().map(str::to_owned)),
        Some("Non-UTF-8 file, 4 bytes".into())
    );
}
