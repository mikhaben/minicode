#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use gpui::{AppContext, Entity, Task, TestAppContext};
use minicode_app_client::rules::diff::Utf16Text;
use minicode_app_client::rules::line_endings::LineEnding;
use minicode_app_client::rules::unified_line::{UnifiedLine, UnifiedLineKind};
use minicode_app_client::rules::workspace_tabs::ChangeKind;
use minicode_connection::link::{CommandError, ConnectInfo};
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::git::{
    GitFileDiffMethod, GitFileDiffParams, GitFileParams, GitStageFileMethod,
};
use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
use minicode_connection::minicode_protocol::workspace::{
    FileParams, FilesReadText, FilesWriteText, WriteTextParams,
};
use minicode_editor::format::FormatOutcome;
use minicode_editor::{EditKind, Editor, EditorLook, Selection};
use minicode_markdown::Block;
use minicode_native::files::document_preview::{PreviewKind, ViewMode, preview_kind};
use minicode_native::files::editor_pane::{EditorPane, EditorPaneEvent};
use minicode_native::files::saver::{FormatPort, SaveSettings, SaveStatus, Saver, WritePort};
use minicode_native::machine::Machine;
use minicode_native::source_control::diff_view::CommentEvent;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

#[derive(Default)]
struct Formats {
    held: Vec<oneshot::Sender<FormatOutcome>>,
}

#[derive(Default)]
struct Writes {
    gated: bool,
    sent: Vec<WriteTextParams>,
    held: Vec<oneshot::Sender<()>>,
}

struct World {
    machine: Machine,
    root: String,
    _server: support::MockServer,
    _runtime: tokio::runtime::Runtime,
}

fn wait<T: 'static>(cx: &mut TestAppContext, label: &str, task: Task<T>) -> T {
    let slot = Rc::new(RefCell::new(None));
    let filled = slot.clone();
    cx.foreground_executor()
        .spawn(async move { *filled.borrow_mut() = Some(task.await) })
        .detach();
    until(cx, label, |_| slot.borrow_mut().take())
}

fn until<T>(
    cx: &mut TestAppContext,
    label: &str,
    mut probe: impl FnMut(&mut TestAppContext) -> Option<T>,
) -> T {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if let Some(value) = probe(cx) {
            return value;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not happen"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn world(cx: &mut TestAppContext) -> World {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let machine = cx.update(|cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), support::options()));
        Machine::local(machines, source, cx)
    });
    let projects =
        cx.update(|cx| machine.request::<ProjectsList>(ProjectsListParams { app: None }, cx));
    let root = wait(cx, "projects.list", projects).expect("projects")[0]
        .cwd
        .clone();
    World {
        machine,
        root,
        _server: server,
        _runtime: runtime,
    }
}

fn write(cx: &mut TestAppContext, world: &World, path: &str, content: &str) {
    let task = cx.update(|cx| {
        world.machine.request::<FilesWriteText>(
            WriteTextParams {
                path: path.into(),
                content: content.into(),
                expected: None,
            },
            cx,
        )
    });
    wait(cx, "files.writeText", task).expect("the file is written");
}

fn disk(cx: &mut TestAppContext, world: &World, path: &str) -> String {
    let task = cx.update(|cx| {
        world
            .machine
            .request::<FilesReadText>(FileParams { path: path.into() }, cx)
    });
    wait(cx, "files.readText", task)
        .expect("the file reads")
        .content
}

fn format_port(formats: &Rc<RefCell<Formats>>) -> FormatPort {
    let formats = formats.clone();
    Rc::new(move |_, _, _, cx| {
        let (reply, answer) = oneshot::channel();
        formats.borrow_mut().held.push(reply);
        cx.background_spawn(async move { answer.await.unwrap_or(FormatOutcome::Skipped) })
    })
}

fn write_port(world: &World, writes: &Rc<RefCell<Writes>>) -> WritePort {
    let (writes, machine) = (writes.clone(), world.machine.clone());
    Rc::new(move |params: WriteTextParams, cx| {
        writes.borrow_mut().sent.push(params.clone());
        let gated = writes.borrow().gated;
        let gate = gated.then(|| {
            let (open, gate) = oneshot::channel();
            writes.borrow_mut().held.push(open);
            gate
        });
        let machine = machine.clone();
        cx.spawn(async move |cx| {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            let task = cx.update(|cx| machine.request::<FilesWriteText>(params, cx));
            task.await.map(|_| ())
        })
    })
}

struct Open {
    editor: Entity<Editor>,
    saver: Entity<Saver>,
    formats: Rc<RefCell<Formats>>,
    writes: Rc<RefCell<Writes>>,
}

fn open(
    cx: &mut TestAppContext,
    world: &World,
    path: &str,
    format_on_save: bool,
    gated: bool,
) -> Open {
    let raw = disk(cx, world, path);
    let formats = Rc::new(RefCell::new(Formats::default()));
    let writes = Rc::new(RefCell::new(Writes {
        gated,
        ..Writes::default()
    }));
    let (format, write) = (format_port(&formats), write_port(world, &writes));
    let machine = world.machine.clone();
    let path = path.to_owned();
    let (editor, saver) = cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let look = EditorLook::minicode(&theme, "Menlo", "Inter");
        let editor = cx.new(|cx| Editor::new(&raw, None, look, cx));
        let settings = SaveSettings {
            format_on_save,
            autosave: false,
        };
        let saver = cx.new(|cx| {
            Saver::new(machine, path, &raw, editor.clone(), settings, cx).with_ports(format, write)
        });
        (editor, saver)
    });
    Open {
        editor,
        saver,
        formats,
        writes,
    }
}

impl Open {
    fn text(&self, cx: &mut TestAppContext) -> String {
        self.editor.read_with(cx, |editor, _| editor.model().text())
    }

    fn type_text(&self, cx: &mut TestAppContext, text: &str) {
        let text = text.to_owned();
        self.editor.update(cx, |editor, cx| {
            editor.update_model(cx, |model| {
                let end = model.len();
                model.edit(
                    vec![(end..end, text.clone())],
                    Selection::new(end + text.len(), end + text.len()),
                    EditKind::Input,
                )
            })
        });
        cx.run_until_parked();
    }

    fn save(&self, cx: &mut TestAppContext) {
        self.saver.update(cx, |saver, cx| saver.save(false, cx));
        cx.run_until_parked();
    }

    fn format(&self, cx: &mut TestAppContext, index: usize, text: &str) {
        let reply = std::mem::replace(
            &mut self.formats.borrow_mut().held[index],
            oneshot::channel().0,
        );
        let _ = reply.send(FormatOutcome::Formatted {
            text: text.into(),
            cursor: 0,
        });
        cx.run_until_parked();
    }

    fn release(&self, index: usize) {
        let gate = std::mem::replace(
            &mut self.writes.borrow_mut().held[index],
            oneshot::channel().0,
        );
        let _ = gate.send(());
    }

    fn formats_held(&self) -> usize {
        self.formats.borrow().held.len()
    }

    fn sent(&self) -> Vec<(String, Option<String>)> {
        self.writes
            .borrow()
            .sent
            .iter()
            .map(|params| (params.content.clone(), params.expected.clone()))
            .collect()
    }

    fn status(&self, cx: &mut TestAppContext) -> SaveStatus {
        self.saver.read_with(cx, |saver, _| saver.status().clone())
    }

    fn dirty(&self, cx: &mut TestAppContext) -> bool {
        self.editor
            .read_with(cx, |editor, _| editor.model().is_dirty())
    }

    fn settled(&self, cx: &mut TestAppContext, label: &str) -> SaveStatus {
        until(cx, label, |cx| {
            let status = self.saver.read_with(cx, |saver, _| saver.status().clone());
            (status != SaveStatus::Saving).then_some(status)
        })
    }
}

#[gpui::test]
fn an_external_change_refuses_the_save_and_discard_reloads_the_disk(cx: &mut TestAppContext) {
    let world = world(cx);
    let path = format!("{}/notes.txt", world.root);
    write(cx, &world, &path, "one\n");
    let file = open(cx, &world, &path, false, false);
    write(cx, &world, &path, "external\n");
    file.type_text(cx, "two\n");
    file.save(cx);
    let status = file.settled(cx, "the save answers");
    assert!(
        matches!(&status, SaveStatus::Failed { conflict: true, message } if message.contains("File changed")),
        "{status:?}"
    );
    assert_eq!(disk(cx, &world, &path), "external\n");
    assert!(file.saver.read_with(cx, |saver, _| saver.pending_disk()));

    file.saver.update(cx, |saver, cx| saver.reload(true, cx));
    until(cx, "the discard reloads the disk", |cx| {
        (file.text(cx) == "external\n").then_some(())
    });
    assert!(!file.dirty(cx), "a discarded buffer is clean");
    assert_eq!(file.status(cx), SaveStatus::Idle);
}

#[gpui::test]
fn a_stale_format_result_writes_nothing_after_a_newer_save(cx: &mut TestAppContext) {
    let world = world(cx);
    let path = format!("{}/race.ts", world.root);
    write(cx, &world, &path, "t1");
    let file = open(cx, &world, &path, true, false);
    file.save(cx);
    file.type_text(cx, "2");
    file.save(cx);
    assert_eq!(file.formats_held(), 2);

    file.format(cx, 1, "T12");
    let status = file.settled(cx, "save B writes");
    assert_eq!(status, SaveStatus::Saved);
    file.format(cx, 0, "T1");
    cx.run_until_parked();

    assert_eq!(file.sent(), vec![("T12".to_owned(), Some("t1".to_owned()))]);
    assert_eq!(disk(cx, &world, &path), "T12");
    assert_eq!(file.text(cx), "T12");
    assert!(!file.dirty(cx));
}

#[gpui::test]
fn typing_during_formatting_drops_the_format_and_writes_the_typing(cx: &mut TestAppContext) {
    let world = world(cx);
    let path = format!("{}/typing.ts", world.root);
    write(cx, &world, &path, "t1");
    let file = open(cx, &world, &path, true, false);
    file.save(cx);
    file.type_text(cx, "+x");
    file.format(cx, 0, "T1");
    file.settled(cx, "save A writes");
    assert_eq!(
        file.sent(),
        vec![("t1+x".to_owned(), Some("t1".to_owned()))]
    );
    assert_eq!(file.text(cx), "t1+x");
    assert!(!file.dirty(cx));
}

#[gpui::test]
fn an_edit_while_the_write_is_in_flight_stays_dirty(cx: &mut TestAppContext) {
    let world = world(cx);
    let path = format!("{}/flight.ts", world.root);
    write(cx, &world, &path, "a");
    let file = open(cx, &world, &path, false, true);
    file.type_text(cx, "b");
    file.save(cx);
    until(cx, "the write starts", |_| {
        (file.writes.borrow().held.len() == 1).then_some(())
    });
    file.type_text(cx, "c");
    file.release(0);
    let status = file.settled(cx, "the write lands");
    assert_eq!(status, SaveStatus::Saved);
    assert_eq!(disk(cx, &world, &path), "ab");
    assert!(file.dirty(cx), "typing after the capture is unsaved");
}

#[gpui::test]
fn a_second_save_queues_behind_the_first_and_expects_its_content(cx: &mut TestAppContext) {
    let world = world(cx);
    let path = format!("{}/queue.ts", world.root);
    write(cx, &world, &path, "a");
    let file = open(cx, &world, &path, false, true);
    file.type_text(cx, "b");
    file.save(cx);
    until(cx, "write A starts", |_| {
        (file.writes.borrow().held.len() == 1).then_some(())
    });
    file.type_text(cx, "c");
    file.save(cx);
    assert_eq!(file.writes.borrow().sent.len(), 1, "B waits for A");

    file.release(0);
    until(cx, "write B starts after A", |_| {
        (file.writes.borrow().held.len() == 2).then_some(())
    });
    let saved_by_a = file
        .editor
        .read_with(cx, |editor, _| editor.model().saved().text());
    assert_eq!(saved_by_a, "a", "a superseded save marks nothing");
    file.release(1);
    file.settled(cx, "write B lands");
    assert_eq!(
        file.sent(),
        vec![
            ("ab".to_owned(), Some("a".to_owned())),
            ("abc".to_owned(), Some("ab".to_owned())),
        ]
    );
    assert_eq!(disk(cx, &world, &path), "abc");
    assert!(!file.dirty(cx));
}

#[gpui::test]
fn a_skipped_format_still_saves(cx: &mut TestAppContext) {
    let world = world(cx);
    let path = format!("{}/skipped.ts", world.root);
    write(cx, &world, &path, "a");
    let file = open(cx, &world, &path, true, false);
    file.type_text(cx, "b");
    file.save(cx);
    let reply = std::mem::replace(&mut file.formats.borrow_mut().held[0], oneshot::channel().0);
    let _ = reply.send(FormatOutcome::Skipped);
    assert_eq!(file.settled(cx, "the save lands"), SaveStatus::Saved);
    assert_eq!(disk(cx, &world, &path), "ab");
}

#[gpui::test]
fn a_crlf_file_with_an_lf_index_stages_lf_hunks_and_comments_reach_chat(cx: &mut TestAppContext) {
    let world = world(cx);
    let relative = "src/eol.txt";
    let path = format!("{}/{relative}", world.root);
    write(cx, &world, &path, "a\nb\n");
    let stage = cx.update(|cx| {
        world.machine.request::<GitStageFileMethod>(
            GitFileParams {
                cwd: world.root.clone(),
                relative: relative.into(),
            },
            cx,
        )
    });
    wait(cx, "git.stageFile", stage).expect("the LF version is staged");
    write(cx, &world, &path, "a\r\nb\r\n");

    let (machine, root, file) = (world.machine.clone(), world.root.clone(), path.clone());
    let (pane, vcx) = cx.add_window_view(|window, cx| {
        EditorPane::new(machine, file, root, Some(ChangeKind::Unstaged), window, cx)
    });
    let base = {
        let started = Instant::now();
        loop {
            vcx.run_until_parked();
            if let Some(base) = pane.read_with(vcx, |pane, _| pane.git().cloned()) {
                break base;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the git base loads"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    assert_eq!((base.index_eol, base.eol_only), (LineEnding::Lf, true));
    pane.update(vcx, |pane, cx| pane.stage_hunk("x\ny\n".into(), cx));
    let editor = pane.read_with(vcx, |pane, _| pane.editor().cloned().expect("ready"));
    let staged_units = Utf16Text::new("x\ny\n").units().to_vec();
    let started = Instant::now();
    loop {
        vcx.run_until_parked();
        let original = editor.read_with(vcx, |editor, _| {
            editor.diff().map(|diff| diff.original().units().to_vec())
        });
        if original.as_deref() == Some(staged_units.as_slice()) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the diff takes the staged text"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let heard = Rc::new(RefCell::new(Vec::new()));
    let sink = heard.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&pane, move |_, event: &EditorPaneEvent, _| {
            sink.borrow_mut().push(event.clone())
        })
        .detach()
    });
    let line = UnifiedLine {
        kind: UnifiedLineKind::Add,
        text: "b".into(),
        old_number: None,
        new_number: Some(2),
        pos: None,
    };
    pane.update_in(vcx, |pane, window, cx| {
        pane.open_comment(line, gpui::point(gpui::px(10.), gpui::px(10.)), window, cx)
    });
    let comment = pane.read_with(vcx, |pane, _| {
        pane.comment().cloned().expect("a comment box")
    });
    comment.update(vcx, |_, cx| {
        cx.emit(CommentEvent::AddToChat("src/eol.txt:2 fix".into()))
    });
    vcx.run_until_parked();
    assert_eq!(
        heard.borrow().as_slice(),
        [EditorPaneEvent::ToChat("src/eol.txt:2 fix".into())]
    );
    assert!(
        pane.read_with(vcx, |pane, _| pane.comment().is_none()),
        "adding closes the box"
    );
    let index = cx.update(|cx| {
        world.machine.request::<GitFileDiffMethod>(
            GitFileDiffParams {
                cwd: world.root.clone(),
                relative: relative.into(),
                staged: true,
            },
            cx,
        )
    });
    let index: Result<_, CommandError> = wait(cx, "git.fileDiff", index);
    assert_eq!(index.expect("the staged diff").current, "x\ny\n");
}

fn ready_pane(
    cx: &mut TestAppContext,
    world: &World,
    path: &str,
    review: Option<ChangeKind>,
) -> (Entity<EditorPane>, gpui::VisualTestContext) {
    let (machine, root, file) = (world.machine.clone(), world.root.clone(), path.to_owned());
    let (pane, vcx) =
        cx.add_window_view(|window, cx| EditorPane::new(machine, file, root, review, window, cx));
    let vcx = vcx.clone();
    let started = Instant::now();
    while pane.read_with(&vcx, |pane, _| pane.editor().is_none()) {
        vcx.run_until_parked();
        assert!(started.elapsed() < Duration::from_secs(20), "{path} opens");
        std::thread::sleep(Duration::from_millis(10));
    }
    (pane, vcx)
}

fn block_kinds(pane: &Entity<EditorPane>, vcx: &mut gpui::VisualTestContext) -> Vec<&'static str> {
    pane.read_with(vcx, |pane, cx| {
        pane.preview()
            .expect("a preview")
            .read(cx)
            .blocks()
            .iter()
            .map(|block| match block.block {
                Block::Heading { .. } => "heading",
                Block::Paragraph(_) => "paragraph",
                _ => "other",
            })
            .collect()
    })
}

#[gpui::test]
fn a_markdown_file_opens_as_its_preview_follows_edits_and_remembers_source(
    cx: &mut TestAppContext,
) {
    let world = world(cx);
    let path = format!("{}/notes.md", world.root);
    write(cx, &world, &path, "---\ntitle: A\n---\n# Heading\n");

    let (pane, mut vcx) = ready_pane(cx, &world, &path, None);
    assert_eq!(
        pane.read_with(&vcx, |pane, _| (pane.preview_kind(), pane.mode())),
        (Some(PreviewKind::Markdown), ViewMode::Preview)
    );
    let preview = pane.read_with(&vcx, |pane, _| pane.preview().cloned().expect("a preview"));
    assert_eq!(
        preview.read_with(&vcx, |preview, _| preview.metadata().map(str::to_owned)),
        Some("title: A".to_owned()),
        "the front matter leaves the body for the Properties box"
    );
    assert_eq!(block_kinds(&pane, &mut vcx), ["heading"]);

    let editor = pane.read_with(&vcx, |pane, _| pane.editor().cloned().expect("ready"));
    editor.update(&mut vcx, |editor, cx| {
        editor.update_model(cx, |model| {
            let end = model.len();
            model.edit(
                vec![(end..end, "\nBody text\n".to_owned())],
                Selection::new(end, end),
                EditKind::Input,
            )
        })
    });
    vcx.run_until_parked();
    assert_eq!(
        block_kinds(&pane, &mut vcx),
        ["heading", "paragraph"],
        "the preview renders the unsaved draft"
    );

    pane.update(&mut vcx, |pane, cx| pane.navigate(4, 1, cx));
    assert_eq!(
        pane.read_with(&vcx, |pane, _| pane.mode()),
        ViewMode::Source,
        "navigating to a line shows the source"
    );
    let (after_line, after_line_cx) = ready_pane(cx, &world, &path, None);
    assert_eq!(
        after_line.read_with(&after_line_cx, |pane, _| pane.mode()),
        ViewMode::Preview,
        "line navigation does not overwrite the remembered view preference"
    );
    pane.update(&mut vcx, |pane, cx| pane.set_mode(ViewMode::Source, cx));
    let (again, again_cx) = ready_pane(cx, &world, &path, None);
    assert_eq!(
        again.read_with(&again_cx, |pane, _| pane.mode()),
        ViewMode::Source,
        "an explicit mode switch is remembered for that file and kind"
    );
    let (review, review_cx) = ready_pane(cx, &world, &path, Some(ChangeKind::Unstaged));
    assert_eq!(
        review.read_with(&review_cx, |pane, _| pane.mode()),
        ViewMode::Source,
        "a review tab opens as source"
    );
}

#[gpui::test]
fn an_svg_file_previews_its_image_and_other_files_have_no_toggle(cx: &mut TestAppContext) {
    assert_eq!(
        [
            "/p/README.MD",
            "/p/a.mdx",
            "/p/b.markdown",
            "/p/c.svg",
            "/p/d.txt",
            "/p/e.html",
            "/p/f.htm",
            "/p/md"
        ]
        .map(preview_kind),
        [
            Some(PreviewKind::Markdown),
            Some(PreviewKind::Markdown),
            Some(PreviewKind::Markdown),
            Some(PreviewKind::Svg),
            None,
            None,
            None,
            None
        ]
    );
    let world = world(cx);
    let path = format!("{}/icon.svg", world.root);
    write(
        cx,
        &world,
        &path,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"12\" height=\"8\"><rect width=\"12\" height=\"8\"/></svg>",
    );
    let (pane, vcx) = ready_pane(cx, &world, &path, None);
    let preview = pane.read_with(&vcx, |pane, _| pane.preview().cloned().expect("a preview"));
    let started = Instant::now();
    let size = loop {
        vcx.run_until_parked();
        if let Some(size) = preview.read_with(&vcx, |preview, _| {
            preview
                .image()
                .map(|image| image.as_ref().map(|image| image.width / image.height).ok())
        }) {
            break size;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the SVG decodes"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(size, Some(1.5));

    let text = format!("{}/plain.txt", world.root);
    write(cx, &world, &text, "plain\n");
    let (plain, plain_cx) = ready_pane(cx, &world, &text, None);
    assert!(
        plain.read_with(&plain_cx, |pane, _| pane.preview().is_none()
            && pane.preview_kind().is_none())
    );
}

#[gpui::test]
fn a_binary_file_opens_to_the_read_failure_with_retry(cx: &mut TestAppContext) {
    let world = world(cx);
    let path = format!("{}/assets/archive.bin", world.root);
    let (machine, root, file) = (world.machine.clone(), world.root.clone(), path.clone());
    let (pane, vcx) =
        cx.add_window_view(|window, cx| EditorPane::new(machine, file, root, None, window, cx));
    let started = Instant::now();
    let failure = loop {
        vcx.run_until_parked();
        if let Some(failure) = pane.read_with(vcx, |pane, _| pane.failure().map(str::to_owned)) {
            break failure;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the binary file is refused"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(failure.to_lowercase().contains("binary"), "{failure}");
    assert!(pane.read_with(vcx, |pane, _| pane.editor().is_none()
        && pane.preview().is_none()));
}
