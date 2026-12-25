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
fn html_opens_in_source_editor_without_preview_and_markdown_uses_floating_pill(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (html_pane, cx) = open(cx, &fixture, "report.html", Some("<h1>Report</h1>"));
    assert_eq!(
        html_pane.read_with(cx, |pane, _| pane.preview_kind()),
        None,
        "HTML files must not have an embedded document preview"
    );
    assert_eq!(
        html_pane.read_with(cx, |pane, _| pane.mode()),
        ViewMode::Source,
        "HTML files must open in the normal source editor"
    );
    assert!(
        html_pane.read_with(cx, |pane, _| pane.preview().is_none()),
        "HTML files must not instantiate DocumentPreview"
    );
    let editor = html_pane.read_with(cx, |pane, _| pane.editor().cloned().expect("html editor"));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.language()),
        Some(EditorLanguage::Html)
    );
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("preview-mode-pill").is_none(),
        "HTML files must not show a Preview/Source pill"
    );
    assert!(
        cx.debug_bounds("preview-header").is_none(),
        "HTML files must not show a preview header"
    );

    let (md_first, cx) = open(cx, &fixture, "first.md", Some("# First\nline 2\n"));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("preview-mode-pill").is_some(),
        "Markdown files must show the floating Preview/Source pill"
    );
    assert!(
        cx.debug_bounds("preview-header").is_none(),
        "Markdown files must not render the full-width preview header bar"
    );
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
fn floating_pill_clears_find_bars_scrollbar_rail_and_works_in_narrow_splits(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(|cx| {
        minicode_editor::element::bind_keys(cx);
        crate::files::document_preview::bind_keys(cx);
    });
    let long_md = format!(
        "# {}\n\n{}\n",
        "Heading ".repeat(20),
        (1..=40)
            .map(|i| format!("Line {i} with trailing content to reach the right edge"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let (short_pane, short_cx) = open(
        cx,
        &fixture,
        "short.md",
        Some("# Short Title\n\nA much longer line on line 3 that sits below the floating pill.\n"),
    );
    short_cx.simulate_resize(gpui::size(px(800.), px(500.)));
    short_pane.update(short_cx, |pane, cx| pane.set_mode(ViewMode::Source, cx));
    short_cx.update(|window, _| window.refresh());
    short_cx.run_until_parked();
    let short_editor =
        short_pane.read_with(short_cx, |pane, _| pane.editor().cloned().expect("editor"));
    assert_eq!(
        short_editor.read_with(short_cx, |editor, _| editor.content_padding_top()),
        minicode_editor::element::CONTENT_PADDING_TOP,
        "short first line must sit beside the floating pill with normal top padding"
    );
    short_pane.update(short_cx, |pane, cx| pane.set_mode(ViewMode::Preview, cx));
    short_cx.run_until_parked();

    let (pane, cx) = open(cx, &fixture, "long2.md", Some(&long_md));
    cx.simulate_resize(gpui::size(px(800.), px(500.)));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    let pill = cx
        .debug_bounds("preview-mode-pill")
        .expect("floating pill in preview");
    let preview = pane.read_with(cx, |pane, _| pane.preview().cloned().expect("preview"));
    preview.update_in(cx, |preview, window, cx| preview.open_find(window, cx));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let find_bar = cx.debug_bounds("preview-find").expect("preview find bar");
    let pill_below_find = cx
        .debug_bounds("preview-mode-pill")
        .expect("floating pill below preview find bar");
    assert!(
        pill_below_find.top() >= find_bar.bottom(),
        "floating pill must drop below the preview find bar: pill={pill_below_find:?} find={find_bar:?}"
    );
    assert!(pill_below_find.top() > pill.top());

    let source_tab = cx
        .debug_bounds("markdown-mode-source")
        .expect("Source button");
    cx.simulate_click(source_tab.center(), gpui::Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(pane.read_with(cx, |pane, _| pane.mode()), ViewMode::Source);

    let editor = pane.read_with(cx, |pane, _| pane.editor().cloned().expect("editor"));
    assert!(
        editor.read_with(cx, |editor, _| editor.content_padding_top())
            > minicode_editor::element::CONTENT_PADDING_TOP,
        "long first line colliding with pill must receive top clearance"
    );
    editor.update(cx, |editor, cx| {
        editor.update_model(cx, |model| {
            let end = model.len();
            model.edit(
                vec![(end..end, "\nDraft edit\n".into())],
                minicode_editor::Selection::new(end, end),
                minicode_editor::EditKind::Input,
            )
        })
    });
    assert!(pane.read_with(cx, |pane, cx| pane.is_dirty(cx)));

    let source_pill = cx
        .debug_bounds("preview-mode-pill")
        .expect("floating pill in source");
    assert!(
        source_pill.right() <= px(800. - minicode_editor::rail::RAIL_WIDTH),
        "floating pill in Source mode must stay clear of the scrollbar rail: {source_pill:?}"
    );

    editor.update_in(cx, |editor, window, cx| {
        editor.open_search(false, window, cx)
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let search_bar = cx
        .debug_bounds("editor-search-panel")
        .expect("editor search panel");
    let pill_below_search = cx
        .debug_bounds("preview-mode-pill")
        .expect("floating pill below editor search panel");
    assert!(
        pill_below_search.top() >= search_bar.bottom(),
        "floating pill must drop below editor search panel: pill={pill_below_search:?} search={search_bar:?}"
    );
    editor.update_in(cx, |editor, window, cx| {
        editor.open_search(true, window, cx)
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let replace = cx
        .debug_bounds("editor-search-panel")
        .expect("replace panel");
    assert!(replace.bottom() > search_bar.bottom());
    assert!(cx.debug_bounds("preview-mode-pill").expect("pill").top() >= replace.bottom());
    editor.update_in(cx, |editor, window, cx| editor.close_search(window, cx));

    cx.simulate_resize(gpui::size(px(210.), px(500.)));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let narrow_preview = cx
        .debug_bounds("markdown-mode-preview")
        .expect("Preview tab in narrow split");
    let narrow_source = cx
        .debug_bounds("markdown-mode-source")
        .expect("Source tab in narrow split");
    assert!(
        narrow_preview.left() >= px(0.) && narrow_source.right() <= px(210.),
        "switcher buttons must remain inside a narrow split: preview={narrow_preview:?} source={narrow_source:?}"
    );
    cx.simulate_click(narrow_preview.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(pane.read_with(cx, |pane, _| pane.mode()), ViewMode::Preview);
    assert!(
        pane.read_with(cx, |pane, cx| pane.is_dirty(cx)),
        "toggling back to Preview preserves dirty state"
    );
}

#[gpui::test]
fn right_clicking_local_html_editor_opens_default_browser_with_encoded_url(
    cx: &mut TestAppContext,
) {
    use std::sync::{Arc, Mutex};

    let fixture = Fixture::new(cx);
    let dir = tempfile::tempdir().expect("temp html dir");
    let html = dir.path().join("my page #2.html");
    std::fs::write(&html, "<h1>Local HTML</h1>").expect("write html");
    let html_str = html.to_string_lossy().into_owned();
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = opened.clone();
    cx.update(|cx| {
        cx.set_global(crate::files::file_actions::DefaultBrowserOverride(
            Arc::new(move |url| {
                sink.lock().expect("opened").push(url.to_owned());
                Ok(())
            }),
        ));
    });
    let (pane, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut pane = EditorPane::new(
            fixture.machine.clone(),
            html_str.clone(),
            dir.path().to_string_lossy().into_owned(),
            None,
            window,
            cx,
        );
        pane.show_text("<h1>Local HTML</h1>", window, cx);
        pane
    });
    cx.simulate_resize(gpui::size(px(640.), px(400.)));
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        opened.lock().expect("opened").is_empty(),
        "opening HTML in editor must never launch the browser automatically"
    );
    assert_eq!(pane.read_with(cx, |pane, _| pane.preview_kind()), None);

    pane.update_in(cx, |pane, window, cx| pane.focus_mode(window, cx));
    let focus = cx
        .update(|window, cx| window.focused(cx))
        .expect("editor focus");
    cx.simulate_mouse_down(
        gpui::point(px(120.), px(120.)),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let item = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("context menu tree")
        .measurements()
        .into_iter()
        .find(|node| {
            node.control.role == "MenuItem"
                && node.control.name == crate::files::file_actions::OPEN_IN_BROWSER_LABEL
        })
        .expect("Open in Default Browser in editor context menu");
    let [x, y, w, h] = item.bounds;
    cx.simulate_click(
        gpui::point(px((x + w / 2.) as f32), px((y + h / 2.) as f32)),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(
        opened.lock().expect("opened").as_slice(),
        [minicode_app_client::rules::file_preview::local_file_url(&html).expect("encoded url")]
    );
    assert!(
        cx.update(|window, _| focus.is_focused(window)),
        "menu selection returns focus"
    );
    cx.simulate_mouse_down(
        gpui::point(px(120.), px(120.)),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.update(|window, _| focus.is_focused(window)),
        "Escape restores editor focus"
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
