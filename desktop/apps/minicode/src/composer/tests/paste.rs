use minicode_platform::SeparateItem;

use super::*;

#[gpui::test]
async fn a_universal_clipboard_image_keeps_its_bytes_after_the_path_expires(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("a synthetic clipboard root");
    let item = dir
        .path()
        .join("group.com.apple.coreservices.useractivityd/shared-pasteboard/items/synthetic-item");
    std::fs::create_dir_all(&item).expect("clipboard item folder");
    let path = item.join("IMG_3108.png");
    let bytes = crate::settings::background_pixels::png_bytes(image::RgbaImage::new(2, 2))
        .expect("synthetic PNG");
    std::fs::write(&path, &bytes).expect("clipboard image");
    cx.write_to_clipboard(gpui::ClipboardItem {
        entries: vec![gpui::ClipboardEntry::ExternalPaths(ExternalPaths(
            vec![path.clone()].into(),
        ))],
    });
    cx.simulate_keystrokes("cmd-v");
    let input = composer(&host, cx);
    cx.condition(&input, |input, _| {
        input
            .files()
            .first()
            .is_some_and(|file| file.photo.is_some())
    })
    .await;
    std::fs::remove_file(path).expect("expire the clipboard item");
    let file = composer(&host, cx).read_with(cx, |input, _| input.files()[0].clone());
    assert_eq!(file.name, "IMG_3108.png");
    assert_eq!(&*file.ready_bytes().await.expect("retained image"), &bytes);
}

#[gpui::test]
fn copied_message_metadata_pastes_text_and_embedded_files_together(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    composer(&host, cx).update(cx, |composer, cx| {
        composer.set_text("left old", cx);
        composer
            .field
            .update(cx, |field, cx| field.select_range(5..8, cx));
    });
    cx.write_to_clipboard(gpui::ClipboardItem::new_string_with_json_metadata(
        "Message".into(),
        serde_json::json!({"text":"Message", "minicodeFiles":[
            {"name":"restored.txt", "mimeType":"text/plain", "bytes":[104,105]}
        ]}),
    ));
    cx.simulate_keystrokes("cmd-v");
    composer(&host, cx).read_with(cx, |composer, cx| {
        assert_eq!(composer.files().len(), 1, "metadata files join the draft");
        assert_eq!(&**composer.files()[0].read().expect("held file"), b"hi");
        assert_eq!(composer.draft(cx).expect("draft").text, "left Message");
    });
}

#[gpui::test]
fn a_folder_copied_in_the_file_manager_pastes_as_a_folder_attachment(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let dir = tempfile::tempdir().expect("a temporary folder");
    let folder = dir.path().join("assets");
    std::fs::create_dir(&folder).expect("a synthetic folder");
    let file = file_at(&dir, "notes.txt");
    cx.write_to_clipboard(gpui::ClipboardItem {
        entries: vec![gpui::ClipboardEntry::ExternalPaths(ExternalPaths(
            vec![folder, file].into(),
        ))],
    });
    cx.simulate_keystrokes("cmd-v");
    let names: Vec<(String, bool)> = composer(&host, cx).read_with(cx, |composer, _| {
        composer
            .files()
            .iter()
            .map(|file| (file.name.clone(), file.is_folder()))
            .collect()
    });
    assert_eq!(
        names,
        [("assets".to_owned(), true), ("notes.txt".to_owned(), false)]
    );
}

fn copied_separately(items: Vec<SeparateItem>, cx: &mut VisualTestContext) {
    let first_text = items.iter().find_map(|item| match item {
        SeparateItem::Text(text) => Some(text.clone()),
        SeparateItem::File(_) | SeparateItem::EncodedImage(..) => None,
    });
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
        first_text.unwrap_or_default(),
    ));
    cx.update(|_, cx| {
        cx.set_global(composer_files::clipboard::SeparateItems(Rc::new(
            move || items.clone(),
        )))
    });
}

fn note(text: &str) -> SeparateItem {
    SeparateItem::Text(text.into())
}

fn shot(bytes: &[u8]) -> SeparateItem {
    SeparateItem::EncodedImage(gpui::ImageFormat::Png, bytes.to_vec())
}

fn typed(host: &Entity<Host>, cx: &mut VisualTestContext) -> String {
    composer(host, cx).read_with(cx, |composer, cx| composer.field.read(cx).text().to_owned())
}

fn attached(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<Vec<u8>> {
    composer(host, cx).read_with(cx, |composer, _| {
        composer
            .files()
            .iter()
            .map(|file| file.read().expect("held bytes").to_vec())
            .collect()
    })
}

#[gpui::test]
fn a_note_copied_with_screenshots_lands_at_the_cursor_and_attaches_each_in_order(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    composer(&host, cx).update(cx, |composer, cx| {
        composer.set_text("before old after", cx);
        composer
            .field
            .update(cx, |field, cx| field.select_range(7..10, cx));
    });
    copied_separately(vec![note("the note"), shot(b"first"), shot(b"second")], cx);
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(
        typed(&host, cx),
        "before the note after",
        "the note replaces the selection once"
    );
    assert_eq!(
        attached(&host, cx),
        [b"first".to_vec(), b"second".to_vec()],
        "the note must not hide the screenshots"
    );
}

#[gpui::test]
fn several_copied_texts_all_paste_one_per_line(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    copied_separately(vec![note("one"), note("two")], cx);
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(
        typed(&host, cx),
        "one\ntwo",
        "the ordinary read keeps only the first text"
    );
    assert!(attached(&host, cx).is_empty());
}

#[gpui::test]
fn a_single_copied_text_or_image_pastes_once_by_shortcut_and_by_a_direct_call(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    cx.update(|_, cx| {
        cx.set_global(composer_files::clipboard::SeparateItems(Rc::new(
            Vec::<SeparateItem>::new,
        )));
    });
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("word ".into()));
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(typed(&host, cx), "word ");
    let pasted = composer(&host, cx).update(cx, |composer, cx| composer.paste(cx));
    assert!(pasted, "a direct call has no field action to fall back on");
    assert_eq!(typed(&host, cx), "word word ");
    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        b"only".to_vec(),
    )));
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(attached(&host, cx), [b"only".to_vec()]);
    assert_eq!(typed(&host, cx), "word word ", "an image types nothing");
}

#[gpui::test]
fn pasting_past_the_attachment_limit_keeps_the_note_and_says_what_was_left_out(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::attachments::MAX_ATTACHMENTS;
    let (host, cx) = open(None, cx);
    let mut items = vec![note("too many")];
    items.extend((0..=MAX_ATTACHMENTS).map(|index| shot(&index.to_be_bytes())));
    copied_separately(items, cx);
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(typed(&host, cx), "too many");
    assert_eq!(attached(&host, cx).len(), MAX_ATTACHMENTS);
    composer(&host, cx).read_with(cx, |composer, _| {
        assert!(
            composer
                .file_notice()
                .is_some_and(|notice| notice.contains("asked for 21")),
            "dropping the last image must be visible: {:?}",
            composer.file_notice()
        )
    });
}

#[gpui::test]
fn a_locked_composer_takes_nothing_from_a_direct_paste(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    copied_separately(vec![note("late"), shot(b"late")], cx);
    let pasted = composer(&host, cx).update(cx, |composer, cx| {
        composer.set_loading(true, cx);
        composer.paste(cx)
    });
    assert!(!pasted);
    assert_eq!(typed(&host, cx), "");
    assert!(attached(&host, cx).is_empty());
}

#[gpui::test]
fn text_pasted_into_a_menu_search_does_not_land_in_the_draft(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(&host, false, serde_json::json!({}), cx);
    cx.simulate_input("/mcp");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let composer = composer(&host, cx);
    assert!(
        !cx.update(|window, cx| { composer.read(cx).field.focus_handle(cx).is_focused(window) }),
        "the server search holds the focus"
    );
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("github".into()));
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(typed(&host, cx), "");
}
