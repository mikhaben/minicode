mod data;
mod images;
mod rows;
mod state;
#[cfg(test)]
mod tests;
mod view;

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Task,
};
use minicode_connection::minicode_protocol::context::*;
use minicode_ui::field::{Field, FieldEvent, FieldKind};

use crate::machine::Machine;
use crate::project_picker::{PickerMode, PickerProject, ProjectPicker, ProjectPickerEvent};
use state::{Deletion, Draft, Operation};

pub enum Event {
    Close,
    AddToChat(Box<Note>),
}

#[derive(Default)]
pub(crate) struct Host {
    pub view: Option<Entity<Notes>>,
    pub open: bool,
}

pub struct Notes {
    pub(crate) title_inset: f32,
    machine: Machine,
    status: Option<minicode_connection::link::MachineStatus>,
    notes: Vec<Note>,
    drafts: HashMap<String, Draft>,
    selected: Option<String>,
    pending_selection: Option<String>,
    title: Entity<Field>,
    body: Entity<Field>,
    project: Entity<ProjectPicker>,
    projects: Vec<PickerProject>,
    cwd: Option<String>,
    loading: bool,
    creating: bool,
    error: Option<String>,
    read_error: Option<String>,
    queue: VecDeque<Operation>,
    working: bool,
    read_generation: u64,
    debounce: Option<Task<()>>,
    list_width: f32,
    rows: minicode_ui::list::RowList<String>,
    listed: Option<u64>,
    resize: Option<(f32, f32)>,
    image_busy: bool,
    image_drag: bool,
    blurs_bound: bool,
    focus_body: bool,
    surface: FocusHandle,
    _feed: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for Notes {}

impl Focusable for Notes {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.surface.clone()
    }
}

impl Notes {
    pub fn new(
        machine: Machine,
        cwd: Option<String>,
        projects: Vec<PickerProject>,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| field("Note title", FieldKind::SingleLine, cx));
        let body = cx.new(|cx| {
            let mut body = field("Note body", FieldKind::MultiLine, cx);
            body.set_placeholder("Write markdown…", cx);
            body.set_height_range(gpui::px(448.), gpui::px(448.), cx);
            body
        });
        let project = cx.new(|cx| {
            let mut picker = ProjectPicker::new("~".into(), cx);
            picker.set_mode(PickerMode::Move);
            picker.set_projects(projects.clone(), cx);
            picker
        });
        let subscriptions = vec![
            cx.observe(&machine.machines, |notes: &mut Self, _, cx| {
                let status = notes.machine.status(cx);
                if notes.status != status {
                    notes.status = status;
                    if matches!(
                        notes.status,
                        Some(minicode_connection::link::MachineStatus::Open { .. })
                    ) {
                        notes.watch(cx);
                        notes.refresh(cx);
                    }
                    cx.notify();
                }
            }),
            cx.subscribe(&title, |notes: &mut Self, _, event, cx| match event {
                FieldEvent::Changed => notes.edited(cx),
                FieldEvent::Submit => notes.flush(true, cx),
                FieldEvent::SubmitSecondary => {}
            }),
            cx.subscribe(&body, |notes: &mut Self, _, event, cx| {
                if *event == FieldEvent::Changed {
                    notes.edited(cx);
                }
            }),
            cx.subscribe(&project, |notes: &mut Self, _, event, cx| {
                if let ProjectPickerEvent::Selected(path) = event
                    && let Some(draft) = notes
                        .selected
                        .as_ref()
                        .and_then(|id| notes.drafts.get_mut(id))
                {
                    draft.note.source_cwd = Some(path.clone());
                    draft.revision += 1;
                    draft.dirty = true;
                    notes
                        .project
                        .update(cx, |picker, cx| picker.set_cwd(path.clone(), None, cx));
                    notes.flush(false, cx);
                }
            }),
        ];
        let mut notes = Self {
            title_inset: 0.,
            status: machine.status(cx),
            machine,
            cwd,
            title,
            body,
            project,
            projects,
            notes: Vec::new(),
            drafts: HashMap::new(),
            selected: None,
            pending_selection: None,
            loading: true,
            creating: false,
            error: None,
            read_error: None,
            queue: VecDeque::new(),
            working: false,
            read_generation: 0,
            debounce: None,
            list_width: 280.,
            rows: minicode_ui::list::RowList::with_uniform_item_height(
                gpui::px(rows::OVERDRAW),
                gpui::px(rows::ESTIMATED_ROW),
            ),
            listed: None,
            resize: None,
            image_busy: false,
            image_drag: false,
            blurs_bound: false,
            focus_body: false,
            surface: cx.focus_handle(),
            _feed: None,
            _subscriptions: subscriptions,
        };
        notes.watch(cx);
        notes.refresh(cx);
        notes
    }

    fn current(&self) -> Option<&Draft> {
        self.selected.as_ref().and_then(|id| self.drafts.get(id))
    }

    pub fn set_context(
        &mut self,
        cwd: Option<String>,
        projects: Vec<PickerProject>,
        cx: &mut Context<Self>,
    ) {
        self.cwd = cwd;
        self.project
            .update(cx, |picker, cx| picker.set_projects(projects.clone(), cx));
        self.projects = projects;
        cx.notify();
    }

    pub(crate) fn reveal_note(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(item_ix) = self.notes.iter().position(|note| note.id == id) {
            self.select(id, cx);
            self.sync_rows();
            self.rows.state().scroll_to(gpui::ListOffset {
                item_ix,
                offset_in_item: gpui::px(0.),
            });
        } else {
            self.pending_selection = Some(id);
        }
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        self.pending_selection = None;
        if let Some(draft) = self
            .selected
            .as_ref()
            .and_then(|id| self.drafts.get_mut(id))
        {
            draft.title_focused = false;
        }
        self.flush(true, cx);
        let Some(note) = self.notes.iter().find(|note| note.id == id).cloned() else {
            return;
        };
        let draft = self
            .drafts
            .entry(id.clone())
            .or_insert_with(|| Draft::new(note));
        self.focus_body = draft.note.title == "Untitled" && draft.note.body.trim().is_empty();
        self.title
            .update(cx, |field, cx| field.set_text(draft.note.title.clone(), cx));
        self.body
            .update(cx, |field, cx| field.set_text(draft.note.body.clone(), cx));
        self.project.update(cx, |picker, cx| {
            picker.set_cwd(
                draft.note.source_cwd.clone().unwrap_or_else(|| "~".into()),
                None,
                cx,
            )
        });
        self.selected = Some(id);
        self.highlight(cx);
        cx.notify();
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        let title = self.title.read(cx).text().to_owned();
        let body = self.body.read(cx).text().to_owned();
        if let Some(draft) = self
            .selected
            .as_ref()
            .and_then(|id| self.drafts.get_mut(id))
        {
            draft.note.title = title;
            draft.note.body = body;
            draft.revision += 1;
            draft.dirty = true;
        }
        self.highlight(cx);
        self.debounce = Some(cx.spawn(async move |notes, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = notes.update(cx, |notes, cx| notes.flush(false, cx));
        }));
        cx.notify();
    }

    fn flush(&mut self, finalize: bool, cx: &mut Context<Self>) {
        self.debounce = None;
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(draft) = self.drafts.get_mut(&id) else {
            return;
        };
        if draft.deletion.is_some() {
            return;
        }
        if finalize {
            draft.note.title = state::title(&draft.note);
            self.title
                .update(cx, |field, cx| field.set_text(draft.note.title.clone(), cx));
        }
        if draft.dirty
            || finalize
                && minicode_display::notes::is_placeholder_slug(&draft.note.slug)
                && !draft.note.title.trim().eq_ignore_ascii_case("untitled")
        {
            self.queue.push_back(Operation::Save { id, finalize });
            self.pump(cx);
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        self.flush(true, cx);
        self.creating = true;
        self.error = None;
        self.queue.push_back(Operation::Create(NoteUpsert {
            id: uuid::Uuid::new_v4().to_string(),
            title: "Untitled".into(),
            body: String::new(),
            source_cwd: self
                .cwd
                .clone()
                .filter(|path| minicode_display::paths::looks_like_project(path)),
            source_session_id: None,
            source_block_id: None,
            scope: None,
            finalize_slug: false,
        }));
        self.pump(cx);
        cx.notify();
    }

    fn delete(&mut self, check_only: bool, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(draft) = self.drafts.get_mut(&id) else {
            return;
        };
        if draft.deletion.is_some()
            && !(check_only && matches!(draft.deletion, Some(Deletion::Uncertain(_))))
        {
            return;
        }
        draft.deletion = Some(Deletion::Pending);
        self.error = None;
        self.debounce = None;
        self.queue.push_back(Operation::Delete { id, check_only });
        self.pump(cx);
        cx.notify();
    }
}

fn field(label: &'static str, kind: FieldKind, cx: &mut Context<Field>) -> Field {
    let mut field = Field::new(kind, cx);
    field.set_label(label);
    field.set_placeholder(label, cx);
    field
}
