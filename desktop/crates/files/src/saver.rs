use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use futures::channel::oneshot;
use gpui::{App, AppContext, Context, Entity, EventEmitter, Task};
use minicode_app_client::rules::line_endings::{
    LineEnding, detect_line_ending, restore_line_ending,
};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::ErrorCode;
use minicode_connection::minicode_protocol::git::{GitStageContentsMethod, GitStageContentsParams};
use minicode_connection::minicode_protocol::workspace::{
    FileParams, FilesReadText, FilesWriteText, WriteTextParams,
};
use minicode_editor::format::FormatOutcome;
use minicode_editor::{Document, EditKind, Editor, EditorEvent, Selection};

use minicode_app_core::machine::Machine;
use minicode_app_core::problem::problem;

pub const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);
pub const DISK_RELOAD_DELAY: Duration = Duration::from_millis(50);
pub const FILE_CHANGED: &str = "file_changed";

#[cfg(test)]
#[path = "saver_watch_tests.rs"]
mod watch_tests;

pub type FormatPort = Rc<dyn Fn(String, String, usize, &mut App) -> Task<FormatOutcome>>;
type QueuedWrite = Task<(u64, Result<Document, CommandError>)>;

pub type WritePort = Rc<dyn Fn(WriteTextParams, &mut App) -> Task<Result<(), CommandError>>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveSettings {
    pub format_on_save: bool,
    pub autosave: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SaveStatus {
    #[default]
    Idle,
    Saving,
    Saved,
    Failed {
        message: String,
        conflict: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaverEvent {
    Written,
    Dirty(bool),
    Problem(String),
}

pub fn format_port() -> FormatPort {
    Rc::new(|path, text, cursor, cx| {
        cx.background_spawn(async move { minicode_editor::format::format(&path, &text, cursor) })
    })
}

pub fn write_port(machine: Machine) -> WritePort {
    Rc::new(move |params, cx| {
        let task = machine.request::<FilesWriteText>(params, cx);
        cx.background_spawn(async move { task.await.map(|_| ()) })
    })
}

pub fn too_large_note(limit: usize, actual: usize) -> String {
    format!("Saved without formatting: {actual} characters is over the {limit} limit")
}

fn is_file_changed(error: &CommandError) -> bool {
    matches!(
        error,
        CommandError::Server(wire)
            if wire.code == ErrorCode::Conflict && wire.reason.as_deref() == Some(FILE_CHANGED)
    )
}

pub struct Saver {
    machine: Machine,
    path: String,
    editor: Entity<Editor>,
    eol: LineEnding,
    baseline: Rc<RefCell<String>>,
    loads: u64,
    generation: u64,
    tail: Option<oneshot::Receiver<()>>,
    format: FormatPort,
    write: WritePort,
    settings: SaveSettings,
    status: SaveStatus,
    note: Option<String>,
    pending_disk: bool,
    dirty: bool,
    watch: Option<super::watch::shared::Binding>,
    autosave: Option<Task<()>>,
    reloading: Option<Task<()>>,
    disk_timer: Option<Task<()>>,
    _changes: gpui::Subscription,
}

impl EventEmitter<SaverEvent> for Saver {}

impl Saver {
    pub fn new(
        machine: Machine,
        path: String,
        disk: &str,
        editor: Entity<Editor>,
        settings: SaveSettings,
        cx: &mut Context<Self>,
    ) -> Self {
        let changes = cx.subscribe(&editor, |saver, _, event: &EditorEvent, cx| match event {
            EditorEvent::Changed => saver.edited(cx),
        });
        let write = write_port(machine.clone());
        let mut saver = Self {
            machine,
            path,
            editor,
            eol: detect_line_ending(disk),
            baseline: Rc::new(RefCell::new(disk.to_owned())),
            loads: 0,
            generation: 0,
            tail: None,
            format: format_port(),
            write,
            settings,
            status: SaveStatus::Idle,
            note: None,
            pending_disk: false,
            dirty: false,
            watch: None,
            autosave: None,
            reloading: None,
            disk_timer: None,
            _changes: changes,
        };
        saver.watch = Some(super::watch::shared::follow(
            &saver.machine,
            &saver.path,
            cx,
            Self::disk_changed,
        ));
        saver
    }

    pub fn with_ports(mut self, format: FormatPort, write: WritePort) -> Self {
        self.format = format;
        self.write = write;
        self
    }

    pub fn status(&self) -> &SaveStatus {
        &self.status
    }

    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn pending_disk(&self) -> bool {
        self.pending_disk
    }

    pub fn baseline(&self) -> String {
        self.baseline.borrow().clone()
    }

    pub fn settings(&self) -> SaveSettings {
        self.settings
    }

    pub fn set_settings(&mut self, settings: SaveSettings, cx: &mut Context<Self>) {
        if settings == self.settings {
            return;
        }
        self.settings = settings;
        if !settings.autosave {
            self.autosave = None;
        }
        cx.notify();
    }

    fn can_autosave(&self) -> bool {
        !self.pending_disk
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        let dirty = self.editor.read(cx).model().is_dirty();
        if dirty != self.dirty {
            self.dirty = dirty;
            cx.emit(SaverEvent::Dirty(dirty));
            if dirty && self.status != SaveStatus::Saving {
                self.status = SaveStatus::Idle;
            }
            if !dirty && self.pending_disk {
                self.reload(false, cx);
            }
        }
        if dirty {
            self.schedule_autosave(cx);
        }
        cx.notify();
    }

    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        self.autosave = None;
        if !self.settings.autosave {
            return;
        }
        self.autosave = Some(cx.spawn(async move |saver, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            let _ = saver.update(cx, |saver, cx| {
                saver.autosave = None;
                if saver.dirty && saver.settings.autosave && saver.can_autosave() {
                    saver.save(true, cx);
                }
            });
        }));
    }

    pub fn save(&mut self, automatic: bool, cx: &mut Context<Self>) {
        let retry = self.autosave.is_some() && self.settings.autosave;
        self.autosave = None;
        self.generation += 1;
        let generation = self.generation;
        self.status = SaveStatus::Saving;
        self.note = None;
        cx.notify();
        let (before, cursor) = {
            let model = self.editor.read(cx).model();
            (model.document(), model.selection().head)
        };
        let format = self
            .settings
            .format_on_save
            .then(|| (self.format)(self.path.clone(), before.text(), cursor, cx));
        cx.spawn(async move |saver, cx| {
            if let Some(format) = format {
                let outcome = format.await;
                if saver
                    .update(cx, |saver, cx| {
                        saver.apply_format(outcome, &before, generation, cx)
                    })
                    .is_err()
                {
                    return;
                }
            }
            let Ok(Some(write)) =
                saver.update(cx, |saver, cx| saver.enqueue(automatic, generation, cx))
            else {
                return;
            };
            let (loads, result) = write.await;
            let _ = saver.update(cx, |saver, cx| {
                saver.finish(result, loads, generation, retry, cx)
            });
        })
        .detach();
    }

    fn apply_format(
        &mut self,
        outcome: FormatOutcome,
        before: &Document,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        match outcome {
            FormatOutcome::Formatted { text, cursor } => {
                let unchanged = self.editor.read(cx).model().doc() == before;
                if unchanged && text != before.text() {
                    self.editor.update(cx, |editor, cx| {
                        editor.update_model(cx, |model| {
                            let caret = cursor.min(text.len());
                            model.edit(
                                vec![(0..model.len(), text)],
                                Selection::new(caret, caret),
                                EditKind::Other,
                            )
                        })
                    });
                }
            }
            FormatOutcome::TooLarge { limit, actual } => {
                self.note = Some(too_large_note(limit, actual));
            }
            FormatOutcome::Skipped => {}
        }
    }

    fn enqueue(
        &mut self,
        automatic: bool,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> Option<QueuedWrite> {
        if generation != self.generation {
            return None;
        }
        if automatic && !self.can_autosave() {
            self.status = SaveStatus::Idle;
            return None;
        }
        let doc = self.editor.read(cx).model().document();
        let content = restore_line_ending(&doc.text(), self.eol);
        let previous = self.tail.take();
        let (done, tail) = oneshot::channel();
        self.tail = Some(tail);
        let (baseline, write, path, loads) = (
            self.baseline.clone(),
            self.write.clone(),
            self.path.clone(),
            self.loads,
        );
        Some(cx.spawn(async move |_, cx| {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let expected = baseline.borrow().clone();
            let task = cx.update(|cx| {
                write(
                    WriteTextParams {
                        path,
                        content: content.clone(),
                        expected: Some(expected),
                    },
                    cx,
                )
            });
            let result = task.await;
            if result.is_ok() {
                *baseline.borrow_mut() = content;
            }
            let _ = done.send(());
            (loads, result.map(|()| doc))
        }))
    }

    fn finish(
        &mut self,
        result: Result<Document, CommandError>,
        loads: u64,
        generation: u64,
        retry: bool,
        cx: &mut Context<Self>,
    ) {
        let current = generation == self.generation;
        match result {
            Ok(doc) => {
                self.sync_mtime(cx);
                cx.emit(SaverEvent::Written);
                if current {
                    self.status = SaveStatus::Saved;
                    self.editor.update(cx, |editor, cx| {
                        editor.update_model(cx, |model| model.mark_saved(doc))
                    });
                    self.edited(cx);
                }
            }
            Err(error) => {
                let conflict = is_file_changed(&error);
                if conflict && loads == self.loads {
                    self.pending_disk = true;
                }
                if current {
                    self.status = SaveStatus::Failed {
                        message: problem(error),
                        conflict,
                    };
                    if retry && self.dirty {
                        self.schedule_autosave(cx);
                    }
                }
            }
        }
        cx.notify();
    }

    pub fn reload(&mut self, force: bool, cx: &mut Context<Self>) {
        let read = self.machine.request::<FilesReadText>(
            FileParams {
                path: self.path.clone(),
            },
            cx,
        );
        self.reloading = Some(cx.spawn(async move |saver, cx| {
            let result = read.await;
            let _ = saver.update(cx, |saver, cx| {
                saver.reloading = None;
                if saver.dirty && !force {
                    saver.pending_disk = true;
                    return;
                }
                match result {
                    Ok(file) => {
                        saver.pending_disk = false;
                        saver.apply_disk(&file.content, cx);
                        if force {
                            saver.status = SaveStatus::Idle;
                        }
                    }
                    Err(error) => cx.emit(SaverEvent::Problem(problem(error))),
                }
                cx.notify();
            });
        }));
    }

    fn apply_disk(&mut self, raw: &str, cx: &mut Context<Self>) {
        self.loads += 1;
        *self.baseline.borrow_mut() = raw.to_owned();
        self.eol = detect_line_ending(raw);
        self.editor.update(cx, |editor, cx| {
            editor.replace_from_disk(raw, cx);
            editor.update_model(cx, |model| {
                let doc = model.document();
                model.mark_saved(doc)
            });
        });
        self.edited(cx);
    }

    pub fn disk_changed(&mut self, cx: &mut Context<Self>) {
        if self.dirty {
            self.pending_disk = true;
            return;
        }
        self.disk_timer = Some(cx.spawn(async move |saver, cx| {
            cx.background_executor().timer(DISK_RELOAD_DELAY).await;
            let _ = saver.update(cx, |saver, cx| saver.reload(false, cx));
        }));
    }

    fn sync_mtime(&mut self, cx: &mut Context<Self>) {
        if let Some(binding) = &self.watch {
            super::watch::shared::sync(binding, &self.path, cx);
        }
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        super::watch::shared::nudge(&self.machine, Some(std::slice::from_ref(&self.path)), cx);
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn retarget(&mut self, path: String, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if path == self.path {
            return;
        }
        self.path = path;
        self.disk_timer = None;
        self.watch = Some(super::watch::shared::follow(
            &self.machine,
            &self.path,
            cx,
            Self::disk_changed,
        ));
        self.watch_window(window, cx);
        cx.notify();
    }

    pub fn watch_window(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if let Some(binding) = &mut self.watch {
            super::watch::shared::in_window(binding, window, cx);
        }
    }

    pub fn stage(
        &mut self,
        cwd: String,
        relative: String,
        contents: &str,
        index_eol: LineEnding,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let task = self.machine.request::<GitStageContentsMethod>(
            GitStageContentsParams {
                cwd,
                relative,
                contents: restore_line_ending(contents, index_eol),
            },
            cx,
        );
        cx.spawn(async move |saver, cx| {
            let result = task.await.map(|_| ()).map_err(problem);
            let _ = saver.update(cx, |saver, cx| match &result {
                Ok(()) => cx.emit(SaverEvent::Written),
                Err(message) => {
                    saver.status = SaveStatus::Failed {
                        message: message.clone(),
                        conflict: false,
                    };
                    cx.notify();
                }
            });
            result
        })
    }
}
