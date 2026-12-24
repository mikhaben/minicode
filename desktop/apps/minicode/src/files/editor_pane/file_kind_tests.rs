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

#[gpui::test]
fn html_opens_in_preview_by_default_and_line_navigation_preserves_kind_preference(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (html_pane, cx) = open(cx, &fixture, "report.html", Some("<h1>Report</h1>"));
    assert_eq!(
        html_pane.read_with(cx, |pane, _| pane.preview_kind()),
        Some(PreviewKind::Html),
        "HTML files must be recognized as previewable"
    );
    assert_eq!(
        html_pane.read_with(cx, |pane, _| pane.mode()),
        ViewMode::Preview,
        "HTML files must default to Preview"
    );
    html_pane.update(cx, |pane, cx| pane.set_mode(ViewMode::Source, cx));
    let editor = html_pane.read_with(cx, |pane, _| pane.editor().cloned().expect("html editor"));
    editor.update(cx, |editor, cx| {
        editor.update_model(cx, |model| {
            let end = model.len();
            model.edit(
                vec![(end..end, "<p>Dirty</p>".into())],
                minicode_editor::Selection::new(end, end),
                minicode_editor::EditKind::Input,
            )
        })
    });
    html_pane.update(cx, |pane, cx| pane.set_mode(ViewMode::Preview, cx));
    assert!(
        html_pane.read_with(cx, |pane, cx| pane.is_dirty(cx)),
        "toggling to Preview must preserve dirty source state"
    );
    html_pane.update(cx, |pane, cx| pane.set_mode(ViewMode::Source, cx));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.model().text()),
        "<h1>Report</h1><p>Dirty</p>"
    );

    let (md_first, cx) = open(cx, &fixture, "first.md", Some("# First\nline 2\n"));
    md_first.update(cx, |pane, cx| pane.navigate(2, 1, cx));
    assert_eq!(
        md_first.read_with(cx, |pane, _| pane.mode()),
        ViewMode::Source
    );
    let (md_second, cx) = open(cx, &fixture, "second.md", Some("# Second\n"));
    assert_eq!(
        md_second.read_with(cx, |pane, _| pane.mode()),
        ViewMode::Preview,
        "line navigation must not overwrite remembered Markdown preview preference"
    );
}

#[gpui::test]
fn large_local_dmg_shows_binary_state_and_reveal_action(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};

    let fixture = Fixture::new(cx);
    let revealed = Arc::new(Mutex::new(Vec::<std::path::PathBuf>::new()));
    let sink = revealed.clone();
    cx.update(|cx| {
        cx.set_global(minicode_ui::file_reveal::FileRevealOverride(Arc::new(
            move |path| {
                sink.lock().expect("revealed").push(path.to_path_buf());
                Ok(())
            },
        )));
    });
    let dir = tempfile::tempdir().expect("temp dmg dir");
    let dmg = dir.path().join("disk.dmg");
    std::fs::File::create(&dmg)
        .expect("create dmg")
        .set_len(10 * 1024 * 1024)
        .expect("10 MiB dmg");
    let dmg_str = dmg.to_string_lossy().into_owned();
    let (pane, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        EditorPane::new(
            fixture.machine.clone(),
            dmg_str.clone(),
            dir.path().to_string_lossy().into_owned(),
            None,
            window,
            cx,
        )
    });
    until(cx, "large dmg finishes binary probe", |cx| {
        pane.read(cx).is_unsupported_binary()
    });
    cx.run_until_parked();
    let reveal_button = cx
        .debug_bounds("editor-reveal")
        .expect("Reveal in Finder button for local binary");
    cx.simulate_click(reveal_button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(revealed.lock().expect("revealed").as_slice(), [dmg]);
}
