use gpui::{EntityInputHandler, ExternalPaths, FileDropEvent, TestAppContext, VisualTestContext};
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::sessions::HostSession;

struct SystemTimeMs;

impl SystemTimeMs {
    fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i64)
    }
}
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::FieldColors;
use minicode_ui::field::{self, Direction, Selection};

use super::*;
use minicode_app_client::rules::skills::Token;

mod antigravity;
mod app_commands;
mod automation_picker;
mod badges;
mod capture;
mod controls;
mod delivery;
mod drop_shape;
mod field_area;
mod glyphs;
mod jobs;
mod keyboard;
mod local_files;
mod mcp_tags;
mod paste;
#[cfg(target_os = "macos")]
mod photo_memory;
mod photo_viewer;
#[cfg(target_os = "macos")]
mod picker_captures;
mod pill_footer;
mod plugin_buttons;
mod remote_drop;
mod stop_all;
mod top_row;
mod undo_lock;
mod usage_section;

struct Host {
    composer: Entity<Composer>,
    events: Vec<ComposerEvent>,
    width: gpui::Pixels,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .on_key_down(minicode_ui::focus::traverse)
            .child(div().w(self.width).child(self.composer.clone()))
    }
}

fn open(draft: Option<Draft>, cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
    open_on(draft, MachineId::local(), cx)
}

fn open_on(
    draft: Option<Draft>,
    machine: MachineId,
    cx: &mut TestAppContext,
) -> (Entity<Host>, &mut VisualTestContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let machine = Machine {
        machines,
        id: machine,
    };
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        field::bind_keys(cx);
        cx.set_global(FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let composer = cx.new(|cx| Composer::new(draft, false, machine, cx));
        cx.subscribe(&composer, |host: &mut Host, _, event, _| {
            host.events.push(event.clone())
        })
        .detach();
        Host {
            composer,
            events: Vec::new(),
            width: px(480.),
        }
    });
    host.update_in(cx, |host, window, cx| {
        window.focus(&host.composer.focus_handle(cx), cx);
    });
    cx.run_until_parked();
    (host, cx)
}

fn events(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<ComposerEvent> {
    host.update(cx, |host, _| host.events.clone())
}

#[gpui::test]
fn a_message_submitted_before_the_session_snapshot_waits_and_dispatches_once(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    let composer = host.read_with(cx, |host, _| host.composer.clone());
    composer.update(cx, |input, cx| {
        input.await_session(cx);
        input.type_and_send("During catch-up", false, cx);
        assert_eq!(input.waiting_text(), Some("During catch-up"));
    });
    cx.run_until_parked();
    assert!(
        !events(&host, cx)
            .iter()
            .any(|event| matches!(event, ComposerEvent::Send { .. }))
    );
    composer.update(cx, |input, cx| {
        input.set_loading(false, cx);
        input.session_loaded(true, cx);
        input.session_loaded(true, cx);
    });
    cx.run_until_parked();
    assert_eq!(events(&host, cx).iter().filter(|event| matches!(event, ComposerEvent::Send { text, .. } if text == "During catch-up")).count(), 1);
}

#[gpui::test]
fn a_message_held_for_the_connection_keeps_the_field_and_says_so_when_send_became_unavailable(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    let composer = host.read_with(cx, |host, _| host.composer.clone());
    composer.update(cx, |input, cx| {
        input.await_connection(cx);
        assert!(!input.locked(), "a connection hold leaves the field usable");
        input.type_and_send("While checking", false, cx);
        assert_eq!(input.waiting_text(), Some("While checking"));
        input.set_send_disabled(true, cx);
        input.session_loaded(true, cx);
        assert_eq!(input.waiting_text(), None);
        assert_eq!(
            input.file_notice(),
            Some("Check your draft before sending.")
        );
        assert_eq!(input.field.read(cx).text(), "While checking");
    });
    cx.run_until_parked();
    assert!(
        !events(&host, cx)
            .iter()
            .any(|event| matches!(event, ComposerEvent::Send { .. }))
    );
}

fn trigger(host: &Entity<Host>, cx: &mut VisualTestContext) -> Option<Trigger> {
    host.update(cx, |host, cx| host.composer.read(cx).trigger().cloned())
}

fn draft(host: &Entity<Host>, cx: &mut VisualTestContext) -> Option<Draft> {
    host.update(cx, |host, cx| host.composer.read(cx).draft(cx))
}

#[gpui::test]
fn the_pill_is_one_send_button_tall_and_a_second_line_adds_the_text_row_above_it(
    cx: &mut TestAppContext,
) {
    let (_host, cx) = open(None, cx);
    assert_eq!(
        cx.debug_bounds("composer").expect("composer").size.height,
        px(46.),
        "1 pt border twice + 6 pt padding twice + the 32 pt send button"
    );
    cx.simulate_input("first");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("second");
    assert_eq!(
        cx.debug_bounds("composer").expect("composer").size.height,
        px(104.),
        "borders 2 + padding 12 + two 2 pt row gaps + the field (6 + 2 lines of 22 + 4) + the 32 pt button row"
    );
}

#[gpui::test]
fn a_cached_edit_restores_recalled_files_and_placed_folder_without_repeating_the_folder_command(
    cx: &mut TestAppContext,
) {
    let (host, first) = open(None, cx);
    let attachment: Attachment = serde_json::from_value(serde_json::json!({"name": "recalled.txt", "path": "/synthetic/recalled.txt", "mimeType": "text/plain", "kind": "file", "size": 4})).expect("recalled attachment");
    composer(&host, first).update(first, |composer, cx| {
        composer.recall("/add-to-folder Keep the edit", vec![attachment.clone()], cx);
        composer
            .menus
            .update(cx, |menus, _| menus.restore_folder_placed(true));
    });
    let kept = draft(&host, first).expect("cached edit");
    assert!(kept.editing && kept.folder_placed);
    let (restored, cx) = open(Some(kept), cx);
    assert!(cx.debug_bounds("composer-cancel-edit").is_some());
    assert!(cx.debug_bounds("composer-file-recalled.txt").is_some());
    cx.simulate_keystrokes("enter");
    let sent = events(&restored, cx);
    assert!(
        matches!(sent.as_slice(), [ComposerEvent::Send { text, attachments, .. }] if text == "Keep the edit" && attachments.len() == 1 && attachments[0].path == attachment.path),
        "{sent:?}"
    );
}

#[gpui::test]
fn switching_harness_recomputes_native_slash_tokens(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    cx.simulate_input("/Review_Code");
    assert_eq!(trigger(&host, cx), None);
    follow(&host, false, serde_json::json!({"harness": "pi"}), cx);
    assert!(
        matches!(trigger(&host, cx), Some(Trigger::Slash(token)) if token.query == "Review_Code")
    );
    follow(&host, false, serde_json::json!({"harness": "claude"}), cx);
    assert_eq!(trigger(&host, cx), None);
}

#[gpui::test]
fn a_kept_draft_comes_back_with_its_text_and_selection(cx: &mut TestAppContext) {
    let kept = Draft {
        text: "fix the 😀 rail".into(),
        selection: Selection {
            range: 4..7,
            direction: Direction::Backward,
        },
        files: Vec::new(),
        mcp_tags: Vec::new(),
        automations: Vec::new(),
        editing: false,
        folder_placed: false,
        workspace_preparation: Default::default(),
    };
    let (host, cx) = open(Some(kept.clone()), cx);
    assert_eq!(draft(&host, cx), Some(kept));
    cx.simulate_input("X");
    assert_eq!(
        draft(&host, cx).map(|draft| draft.text),
        Some("fix X 😀 rail".into())
    );
}

#[gpui::test]
fn a_send_disabled_composer_ignores_enter_and_keeps_the_text(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    host.update(cx, |host, cx| {
        host.composer
            .update(cx, |composer, cx| composer.set_send_disabled(true, cx))
    });
    cx.simulate_input("ship it");
    cx.simulate_keystrokes("enter cmd-enter");
    assert_eq!(events(&host, cx), []);
    assert_eq!(
        host.update(cx, |host, cx| host.composer.read(cx).primary_action(cx)),
        ComposerPrimaryAction::DisabledSend
    );
    assert_eq!(
        draft(&host, cx).map(|draft| draft.text),
        Some("ship it".into())
    );
    host.update(cx, |host, cx| {
        host.composer
            .update(cx, |composer, cx| composer.set_send_disabled(false, cx))
    });
    cx.simulate_keystrokes("enter");
    assert_eq!(
        events(&host, cx),
        [ComposerEvent::Send {
            text: "ship it".into(),
            opposite: false,
            attachments: Vec::new(),
        }]
    );
}

#[gpui::test]
fn enter_sends_the_text_and_keeps_it_until_the_send_is_accepted(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    cx.simulate_input("  ");
    cx.simulate_keystrokes("enter");
    assert_eq!(events(&host, cx), []);
    cx.simulate_input("ship it");
    cx.simulate_keystrokes("enter cmd-enter");
    let sent = |opposite| ComposerEvent::Send {
        text: "  ship it".into(),
        opposite,
        attachments: Vec::new(),
    };
    assert_eq!(events(&host, cx), [sent(false), sent(true)]);
    assert_eq!(
        draft(&host, cx).map(|draft| draft.text),
        Some("  ship it".into())
    );
    host.update(cx, |host, cx| {
        host.composer.update(cx, |composer, cx| composer.clear(cx))
    });
    assert_eq!(draft(&host, cx), None);
}

#[gpui::test]
fn the_trigger_follows_the_caret_not_only_edits(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    cx.simulate_input("see @sr");
    let mention = Some(Trigger::Mention(Token {
        start: 4,
        end: 7,
        query: "sr".into(),
    }));
    assert_eq!(trigger(&host, cx), mention);
    cx.simulate_input(" now");
    assert_eq!(trigger(&host, cx), None);
    cx.simulate_keystrokes("alt-left alt-left");
    assert_eq!(
        trigger(&host, cx),
        Some(Trigger::Mention(Token {
            start: 4,
            end: 7,
            query: String::new(),
        }))
    );
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(trigger(&host, cx), None);
}

#[gpui::test]
fn an_ime_composition_neither_sends_nor_opens_a_picker(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    cx.simulate_input("@");
    let field = host.update(cx, |host, cx| host.composer.read(cx).field.clone());
    field.update_in(cx, |field, window, cx| {
        field.replace_and_mark_text_in_range(None, "か", None, window, cx);
    });
    assert_eq!(trigger(&host, cx), None);
    cx.simulate_keystrokes("enter");
    assert_eq!(events(&host, cx), []);
    field.update_in(cx, |field, window, cx| field.unmark_text(window, cx));
    assert_eq!(
        trigger(&host, cx),
        Some(Trigger::Mention(Token {
            start: 0,
            end: 2,
            query: "か".into(),
        }))
    );
}

fn highlights(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<Highlight> {
    host.update(cx, |host, cx| host.composer.read(cx).highlights().to_vec())
}

#[gpui::test]
fn known_commands_skills_and_mentions_are_coloured_as_the_text_changes(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    cx.simulate_input("/compact @src now");
    assert!(highlights(&host, cx).is_empty());
    host.update(cx, |host, cx| {
        host.composer.update(cx, |composer, cx| {
            composer.set_vocabulary(
                HashMap::from([("compact".to_owned(), SlashKind::Command)]),
                HashSet::from(["src".to_owned()]),
                cx,
            )
        })
    });
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    assert_eq!(
        highlights(&host, cx),
        [
            Highlight {
                range: 0..8,
                color: theme.command
            },
            Highlight {
                range: 9..13,
                color: theme.link
            }
        ]
    );
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("x /compact");
    assert_eq!(
        highlights(&host, cx),
        [Highlight {
            range: 2..10,
            color: theme.command
        }]
    );
}

fn composer(host: &Entity<Host>, cx: &mut VisualTestContext) -> Entity<Composer> {
    host.update(cx, |host, _| host.composer.clone())
}

#[gpui::test]
fn undo_puts_back_the_sent_files_as_the_machine_holds_them_without_reading_their_paths_here(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::SendingMessage;
    use minicode_ui::draft_files::Bytes;
    let (host, cx) = open(None, cx);
    let pixels = crate::settings::background_pixels::png_bytes(image::RgbaImage::new(2, 2))
        .expect("a synthetic png");
    let photo = cx.update(|_, cx| {
        minicode_ui::photos::decoded_image(
            minicode_app_client::rules::blobs::Blob {
                name: "shot.png".into(),
                mime_type: "image/png".into(),
                size: pixels.len() as u64,
                bytes: pixels.clone(),
            },
            cx.svg_renderer(),
        )
        .expect("a decoded photo")
    });
    let message: SendingMessage = serde_json::from_value(serde_json::json!({
        "id": "cmd-1",
        "method": "send",
        "text": "look",
        "until": 0,
        "attachments": [
            {"blobId": "blob-1", "name": "shot.png", "mimeType": "image/png", "kind": "image", "size": pixels.len()},
            {"path": "/srv/only-on-that-machine/notes.txt", "name": "notes.txt", "mimeType": "text/plain", "kind": "file", "size": 5}
        ]
    }))
    .expect("a held message");
    let composer = composer(&host, cx);
    composer.update(cx, |composer, cx| {
        let mut shot = DraftFile::new(
            Bytes::Held(std::sync::Arc::new(pixels.clone())),
            "shot.png",
            Some("image/png"),
            pixels.len() as u64,
        );
        shot.photo = Some(photo);
        let notes = DraftFile::new(
            Bytes::Held(std::sync::Arc::new(b"notes".to_vec())),
            "notes.txt",
            Some("text/plain"),
            5,
        );
        composer.files = vec![shot, notes];
        let prepared = composer
            .files
            .iter()
            .map(|file| file.id.clone())
            .zip(message.attachments.clone())
            .collect();
        composer.emit_with_files("look".into(), false, prepared, cx);
        composer.clear(cx);
        composer.restore(&message, cx);
    });
    composer.read_with(cx, |composer, _| {
        let files = composer.files();
        assert_eq!(
            files
                .iter()
                .map(|file| file.backend_attachment().cloned())
                .collect::<Vec<_>>(),
            message
                .attachments
                .into_iter()
                .map(Some)
                .collect::<Vec<_>>(),
            "both files come back as the references the machine holds"
        );
        assert!(
            files[0].photo.is_some(),
            "the image keeps its decoded photo"
        );
    });
}

fn file_at(dir: &tempfile::TempDir, name: &str) -> std::path::PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, b"synthetic").expect("a synthetic file");
    path
}

fn add_paths(host: &Entity<Host>, paths: &[std::path::PathBuf], cx: &mut VisualTestContext) {
    let composer = composer(host, cx);
    let files = paths
        .iter()
        .filter_map(|path| DraftFile::from_entry(path))
        .collect();
    composer.update(cx, |composer, cx| composer.add(files, cx));
    cx.run_until_parked();
}

fn sent_attachments(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<Attachment> {
    events(host, cx)
        .into_iter()
        .find_map(|event| match event {
            ComposerEvent::Send { attachments, .. } => Some(attachments),
            _ => None,
        })
        .expect("a send")
}

#[gpui::test]
fn files_on_this_machine_are_sent_by_their_paths_with_the_text(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let dir = tempfile::tempdir().expect("a temp dir");
    let folder = dir.path().join("src");
    std::fs::create_dir(&folder).expect("a folder");
    add_paths(&host, &[file_at(&dir, "notes.txt"), folder.clone()], cx);
    assert!(cx.debug_bounds("composer-file-notes.txt").is_some());
    assert!(cx.debug_bounds("composer-file-src").is_some());
    cx.simulate_input("see these");
    cx.simulate_keystrokes("enter");
    let sent = sent_attachments(&host, cx);
    let paths: Vec<_> = sent
        .iter()
        .map(|file| (file.path.clone(), file.blob_id.clone()))
        .collect();
    assert_eq!(
        paths,
        [
            (
                dir.path().join("notes.txt").to_str().map(str::to_owned),
                None
            ),
            (folder.to_str().map(str::to_owned), None)
        ]
    );
}

#[gpui::test]
fn files_alone_make_a_message_and_clearing_after_the_send_takes_them(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let dir = tempfile::tempdir().expect("a temp dir");
    add_paths(&host, &[file_at(&dir, "notes.txt")], cx);
    let composer = composer(&host, cx);
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.primary_action(cx)),
        ComposerPrimaryAction::Send
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(sent_attachments(&host, cx).len(), 1);
    assert!(
        draft(&host, cx).is_some(),
        "the files stay until the send is taken"
    );
    composer.update(cx, |composer, cx| composer.clear(cx));
    assert_eq!(draft(&host, cx), None);
}

#[gpui::test]
fn a_folder_for_another_machine_is_refused_and_the_draft_kept(cx: &mut TestAppContext) {
    let (host, cx) = open_on(None, MachineId("remote".into()), cx);
    let dir = tempfile::tempdir().expect("a temp dir");
    let folder = dir.path().join("src");
    std::fs::create_dir(&folder).expect("a folder");
    add_paths(&host, &[folder], cx);
    let before = draft(&host, cx).expect("draft with the folder");
    cx.simulate_keystrokes("enter");
    let events = events(&host, cx);
    let [ComposerEvent::SendNotice(notice)] = events.as_slice() else {
        panic!("one workspace notice and no send, got {events:?}");
    };
    assert_eq!(notice.key, "send-files");
    assert_eq!(
        notice.reason,
        "Folder attachments require local file access: src. Attach individual files instead."
    );
    assert!(cx.debug_bounds("composer-file-notice").is_none());
    assert_eq!(draft(&host, cx), Some(before));
}

#[gpui::test]
fn a_draft_keeps_its_files_across_a_session_switch_and_a_chip_removes_its_file(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let kept = Draft {
        text: String::new(),
        selection: Selection::caret(0),
        files: vec![DraftFile::from_path(&file_at(&dir, "notes.txt")).expect("a file")],
        mcp_tags: Vec::new(),
        automations: Vec::new(),
        editing: false,
        folder_placed: false,
        workspace_preparation: Default::default(),
    };
    let (host, cx) = open(Some(kept.clone()), cx);
    assert_eq!(draft(&host, cx), Some(kept));
    let remove = cx
        .debug_bounds("composer-remove-notes.txt")
        .expect("the chip's remove")
        .center();
    cx.simulate_click(remove, gpui::Modifiers::none());
    assert_eq!(draft(&host, cx), None);
    assert!(cx.debug_bounds("composer-file-notes.txt").is_none());
}

#[gpui::test]
fn the_plus_button_opens_add_to_message_with_upload_file(cx: &mut TestAppContext) {
    let (_host, cx) = open(None, cx);
    assert!(cx.debug_bounds("composer-plus-menu").is_none());
    let plus = cx.debug_bounds("composer-plus").expect("the plus").center();
    cx.simulate_click(plus, gpui::Modifiers::none());
    assert!(cx.debug_bounds("composer-upload-file").is_some());
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("composer-plus-menu").is_none());
}

#[gpui::test]
fn a_dropped_file_attaches_and_a_drop_of_missing_files_says_so(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let dir = tempfile::tempdir().expect("a temp dir");
    let zone = cx
        .debug_bounds("composer-drop")
        .expect("the drop zone")
        .center();
    let drop = |paths: Vec<std::path::PathBuf>, cx: &mut VisualTestContext| {
        cx.simulate_event(FileDropEvent::Entered {
            position: zone,
            paths: ExternalPaths(paths.into()),
        });
        cx.simulate_event(FileDropEvent::Submit { position: zone });
        cx.run_until_parked();
    };
    drop(vec![file_at(&dir, "dropped.txt")], cx);
    assert!(cx.debug_bounds("composer-file-dropped.txt").is_some());
    drop(vec![dir.path().join("gone.txt")], cx);
    let composer = composer(&host, cx);
    assert_eq!(
        composer.read_with(cx, |composer, _| composer.file_notice().map(str::to_owned)),
        Some(DROP_MISSED.to_owned())
    );
}

#[gpui::test]
fn an_explorer_row_from_this_mac_attaches_its_local_path(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = file_at(&dir, "row.txt").to_string_lossy().into_owned();
    let composer = composer(&host, cx);
    let row = DraggedFile {
        path: path.clone(),
        name: "row.txt".into(),
        machine: composer.read_with(cx, |composer, _| composer.machine.clone()),
    };
    composer.update(cx, |composer, cx| composer.drop_row(&row, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-file-row.txt").is_some());
}

fn host_session(busy: bool, extra: serde_json::Value) -> HostSession {
    let mut session = serde_json::json!({
        "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
        "runtimeMode": "supervised", "title": "S", "cwd": "/work", "blocks": []
    });
    if let (Some(session), Some(extra)) = (session.as_object_mut(), extra.as_object()) {
        session.extend(extra.clone());
    }
    serde_json::from_value(serde_json::json!({
        "projectId": "p", "app": "minicode", "revision": 1,
        "status": if busy { "running" } else { "idle" },
        "runId": if busy { Some("run-1") } else { None },
        "createdAt": 0, "updatedAt": 0, "session": session
    }))
    .expect("a synthetic host session")
}

fn follow(host: &Entity<Host>, busy: bool, extra: serde_json::Value, cx: &mut VisualTestContext) {
    let composer = composer(host, cx);
    let session = host_session(busy, extra);
    composer.update(cx, |composer, cx| {
        composer.set_busy(busy, cx);
        composer.follow_session(&session, cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_toolbar_waits_for_the_sessions_models_and_offers_retry_when_they_fail(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::models::ModelCatalogState;
    use minicode_connection::minicode_protocol::HarnessId;
    use minicode_connection::model_catalogs::ModelCatalogs;
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "model": "claude:opus-5-5" }),
        cx,
    );
    let composer = composer(&host, cx);
    cx.simulate_input("ship it");
    let drawn = |cx: &mut VisualTestContext, selector: &'static str| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.debug_bounds(selector).is_some()
    };
    let action = |cx: &mut VisualTestContext| {
        composer.read_with(cx, |composer, cx| composer.primary_action(cx))
    };
    assert!(drawn(cx, "composer-models-status"), "Loading models… shows");
    assert!(!drawn(cx, "composer-model"));
    assert_eq!(action(cx), ComposerPrimaryAction::DisabledSend);
    cx.simulate_keystrokes("enter");
    assert_eq!(events(&host, cx), [], "a send waits for the models");
    let claude = HarnessId::new("claude");
    let set = |state: ModelCatalogState, cx: &mut VisualTestContext| {
        let machine = composer.read_with(cx, |composer, _| composer.machine.clone());
        cx.update(|_, cx| {
            ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
                catalogs.set_state(&machine.machines, &machine.id, Some("p"), state, cx)
            })
        });
    };
    set(
        ModelCatalogState::default()
            .failed(claude, "models.list failed")
            .expect("a failed catalog"),
        cx,
    );
    assert!(
        drawn(cx, "composer-models-retry"),
        "a failed catalog offers Retry"
    );
    assert_eq!(action(cx), ComposerPrimaryAction::DisabledSend);
    let catalog = serde_json::from_value(serde_json::json!({
        "models": {"claude": [{"id": "claude:opus-5-5", "harness": "claude", "name": "Claude Opus 5.5"}]},
        "errors": {}
    }))
    .expect("a catalog");
    let verified = ModelCatalogState::default()
        .read(claude, &catalog)
        .expect("a read catalog");
    set(verified.clone(), cx);
    assert!(
        drawn(cx, "composer-model"),
        "the picker replaces the status"
    );
    assert!(!drawn(cx, "composer-models-status"));
    assert_eq!(action(cx), ComposerPrimaryAction::Send);
    assert!(verified.loading(claude).is_none());
    assert!(verified.request_failed(claude, "Lost the link").is_none());
    set(verified, cx);
    assert!(drawn(cx, "composer-model"));
    assert_eq!(action(cx), ComposerPrimaryAction::Send);
}

#[gpui::test]
fn an_active_session_shows_no_workspace_bubble_and_a_removed_worktree_keeps_its_recovery_picker(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    let composer = composer(&host, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "blocks": [{ "id": "u", "role": "user", "text": "Started" }] }),
        cx,
    );
    assert!(cx.debug_bounds("composer-workspace-bubble").is_none());
    assert!(cx.debug_bounds("branch-picker").is_none());
    follow(
        &host,
        false,
        serde_json::json!({ "worktreeCwd": "/gone", "worktreeRemoved": true }),
        cx,
    );
    assert!(cx.debug_bounds("working-copy-picker").is_some());
    assert!(cx.debug_bounds("composer-workspace-bubble").is_none());
    let tree: minicode_connection::minicode_protocol::worktrees::Worktree =
        serde_json::from_value(serde_json::json!({
            "path": "/work", "head": "abc1234", "isMain": true,
            "locked": false, "prunable": false, "missing": false,
            "dirty": null, "unpushed": null, "sessionIds": []
        }))
        .expect("a worktree");
    composer.update(cx, |composer, cx| composer.select_worktree(&tree, cx));
    assert!(composer.read_with(cx, |composer, _| composer.locked()));
    cx.run_until_parked();
    assert!(!composer.read_with(cx, |composer, _| composer.locked()));
    assert!(
        composer
            .read_with(cx, |composer, _| composer.file_notice().map(str::to_owned))
            .is_some()
    );
    assert!(cx.debug_bounds("composer-file-notice").is_some());
    follow(
        &host,
        false,
        serde_json::json!({ "blocks": [{ "id": "u", "role": "user", "text": "Started" }] }),
        cx,
    );
    assert!(cx.debug_bounds("working-copy-picker").is_none());
    assert!(cx.debug_bounds("composer-workspace-bubble").is_none());
}

#[gpui::test]
fn an_escape_with_nothing_running_arms_nothing(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(&host, false, serde_json::json!({}), cx);
    cx.simulate_keystrokes("escape escape");
    assert_eq!(events(&host, cx), []);
    assert!(cx.debug_bounds("composer-stop").is_none());
}

#[gpui::test]
fn with_no_turn_running_stop_asks_before_it_stops_the_background_work(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "backgroundTasks": ["dev server"], "backgroundAgents": 0 }),
        cx,
    );
    let stop = cx
        .debug_bounds("composer-stop")
        .expect("Stop all's stop")
        .center();
    cx.simulate_click(stop, gpui::Modifiers::none());
    assert_eq!(events(&host, cx), [], "the confirmation comes first");
    assert!(cx.debug_bounds("stop-all-modal").is_some());
    cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let located = minicode_ui::locator::located(cx).to_vec();
        let cancel = minicode_ui::locator::find(
            &located,
            &minicode_ui::locator::Find::Id("stop-all-cancel".into()),
            None,
        )
        .expect("Cancel")
        .clone();
        minicode_ui::locator::press(&cancel, window, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("stop-all-modal").is_none());
    follow(
        &host,
        true,
        serde_json::json!({ "backgroundTasks": ["dev server"] }),
        cx,
    );
    let stop = cx
        .debug_bounds("composer-stop")
        .expect("a turn's stop")
        .center();
    cx.simulate_click(stop, gpui::Modifiers::none());
    assert_eq!(events(&host, cx), [ComposerEvent::Stop]);
    assert!(cx.debug_bounds("stop-all-modal").is_none());
}

#[gpui::test]
fn undo_offers_only_this_devices_held_message(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let until = SystemTimeMs::now() + 2_500;
    let held = serde_json::json!({ "sending": [
        { "id": "cmd-1", "method": "send", "text": "ship it", "until": until }
    ]});
    follow(&host, false, held.clone(), cx);
    assert!(
        cx.debug_bounds("composer-undo").is_none(),
        "another device's message"
    );
    let composer = composer(&host, cx);
    composer.update(cx, |composer, cx| composer.sent("cmd-1".into(), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-undo").is_some());
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.primary_action(cx)),
        ComposerPrimaryAction::Undo
    );
}

#[gpui::test]
fn a_message_the_machine_refused_says_not_sent_with_edit_and_remove(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "sending": [{
            "id": "cmd-1", "method": "send", "text": "ship it", "until": 1,
            "refused": { "code": "conflict", "message": "The session was archived",
                "retryable": false, "uncertain": false }
        }]}),
        cx,
    );
    assert!(cx.debug_bounds("session-notice").is_some());
    assert!(cx.debug_bounds("composer-undo").is_none());
}

#[gpui::test]
fn the_context_ring_waits_for_both_halves_and_compact_now_asks_the_machine(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "context": { "used": 88000 } }),
        cx,
    );
    assert!(
        cx.debug_bounds("composer-context").is_none(),
        "no window, no ring"
    );
    follow(
        &host,
        false,
        serde_json::json!({ "context": { "used": 88000, "window": 200000 } }),
        cx,
    );
    let ring = cx
        .debug_bounds("composer-context")
        .expect("the ring")
        .center();
    cx.simulate_click(ring, gpui::Modifiers::none());
    let compact = cx
        .debug_bounds("composer-compact")
        .expect("Compact now")
        .center();
    cx.simulate_click(compact, gpui::Modifiers::none());
    cx.run_until_parked();
    let composer = composer(&host, cx);
    let notice = composer.read_with(cx, |composer, _| composer.file_notice().map(str::to_owned));
    assert!(
        notice.is_some_and(|notice| notice.starts_with("Compacting failed")),
        "the unconnected machine refused the compact it was sent"
    );
    assert!(
        cx.debug_bounds("composer-compact").is_none(),
        "the menu closes"
    );
}

#[gpui::test]
fn compact_waits_for_a_running_turn_and_a_removed_worktree_offers_none(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let full = serde_json::json!({ "context": { "used": 190000, "window": 200000 } });
    follow(&host, true, full.clone(), cx);
    let ring = cx
        .debug_bounds("composer-context")
        .expect("the ring")
        .center();
    cx.simulate_click(ring, gpui::Modifiers::none());
    let compact = cx
        .debug_bounds("composer-compact")
        .expect("Compact now")
        .center();
    cx.simulate_click(compact, gpui::Modifiers::none());
    cx.run_until_parked();
    let composer = composer(&host, cx);
    assert_eq!(
        composer.read_with(cx, |composer, _| composer.file_notice().map(str::to_owned)),
        None
    );
    cx.simulate_click(ring, gpui::Modifiers::none());
    follow(
        &host,
        false,
        serde_json::json!({ "context": { "used": 190000, "window": 200000 }, "worktreeRemoved": true }),
        cx,
    );
    let ring = cx
        .debug_bounds("composer-context")
        .expect("the ring")
        .center();
    cx.simulate_click(ring, gpui::Modifiers::none());
    assert!(cx.debug_bounds("composer-compact").is_none());
}
