use gpui::{
    AnyElement, AppContext, Context, Entity, FocusHandle, IntoElement, ParentElement, Styled,
    Subscription, Window, div, px, relative,
};
use minicode_connection::minicode_protocol::history::SessionFolder;
use minicode_ui::field::Selection;

use super::{Composer, ComposerEvent};
use crate::composer_files;
use crate::composer_menus::{ComposerMenus, MenuContext, MenusEvent, slash_insertion};
use crate::machine::Machine;
use crate::session_review::work_cwd;
use minicode_app_client::rules::app_commands::{
    AppCommandGate, RESERVED_COMMANDS, app_commands, can_compact, consume_objective_command,
    consume_session_folder_command, is_compact_command, is_operator_command,
};
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_connection::minicode_protocol::sessions::{
    Block, SessionDraftParams, SessionStatus, SessionsDraft,
};

const MENU_GAP: f32 = 4.;
pub const DRAFT_FAILED: &str = "Saving the draft failed";

pub(super) fn mount(
    machine: Machine,
    native: bool,
    return_focus: FocusHandle,
    cx: &mut Context<Composer>,
) -> (Entity<ComposerMenus>, Subscription) {
    let menus = cx.new(|_| ComposerMenus::new(machine, native, &RESERVED_COMMANDS, return_focus));
    let events = cx.subscribe(
        &menus,
        |composer: &mut Composer, menus, event, cx| match event {
            MenusEvent::Insert { text, caret } => composer.insert_pick(text.clone(), *caret, cx),
            MenusEvent::Command { skill, token } => {
                let text = composer.field.read(cx).text().to_owned();
                let (text, caret) = slash_insertion(&text, token, &skill.invocation);
                composer.insert_pick(text, caret, cx);
            }
            MenusEvent::PlaceInFolder(target) => {
                cx.emit(ComposerEvent::PlaceInFolder(target.clone()))
            }
            MenusEvent::ManageMcp => cx.emit(ComposerEvent::OpenMcpSettings),
            MenusEvent::AddObjective => composer.add_objective(None, cx),
            MenusEvent::TurnOnOperator => {
                if !composer.operator_on() {
                    composer.turn_operator(true, cx);
                }
            }
            MenusEvent::Vocabulary => {
                let (kinds, labels) = {
                    let menus = menus.read(cx);
                    (menus.slash_kinds(), menus.mention_labels())
                };
                composer.set_vocabulary(kinds, labels, cx);
            }
        },
    );
    (menus, events)
}

impl Composer {
    pub(super) fn follow_command_harness(
        &mut self,
        harness: &minicode_connection::minicode_protocol::HarnessId,
        cx: &mut Context<Self>,
    ) {
        let native = minicode_app_client::rules::skills::has_native_commands(harness);
        if self.native_commands != native {
            self.native_commands = native;
            self.menus
                .update(cx, |menus, cx| menus.set_native_commands(native, cx));
            self.track_trigger(cx);
        }
    }

    pub(super) fn follow_menus(&mut self, host: &HostSession, cx: &mut Context<Self>) {
        self.follow_operator(host);
        self.follow_objectives(host);
        let context = MenuContext {
            session_id: Some(host.session.id.clone()),
            project_id: None,
            harness: host.session.harness.to_string(),
            project_cwd: host.session.cwd.clone(),
            execution_cwd: work_cwd(host).to_owned(),
        };
        let save_draft = host.status != SessionStatus::Running
            && !host
                .session
                .blocks
                .iter()
                .any(|block| matches!(block.as_ref(), Block::User(user) if user.draft))
            && self.inbox.is_none()
            && self.note.is_none();
        self.offer_draft(save_draft);
        let gate = AppCommandGate {
            save_draft,
            objectives: self.objectives_offered(),
            operator: self.operator_offered(),
            compact: can_compact(host.session.harness.as_str()),
        };
        self.menus.update(cx, |menus, cx| {
            menus.set_context(context, cx);
            menus.set_commands(app_commands(gate), cx);
        });
    }

    pub fn set_session_folders(
        &mut self,
        folders: Option<Vec<SessionFolder>>,
        cx: &mut Context<Self>,
    ) {
        self.menus
            .update(cx, |menus, cx| menus.set_folders(folders, cx));
    }

    pub(super) fn leading_command(
        &mut self,
        text: String,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.run_leading_command(&text, cx) {
            return None;
        }
        let menus = self.menus.read(cx);
        let rest = consume_session_folder_command(&text).filter(|_| menus.folder_placed());
        match rest {
            None => Some(menus.outgoing(&text)),
            Some(rest) if !rest.is_empty() || !self.files.is_empty() || self.note.is_some() => {
                Some(menus.outgoing(rest))
            }
            Some(_) => None,
        }
    }

    pub(super) fn mcp_highlights(&self, text: &str, cx: &gpui::App) -> Vec<std::ops::Range<usize>> {
        self.menus.read(cx).mcp_highlights(text)
    }

    fn runs_on_enter(&self, cx: &gpui::App) -> bool {
        let text = self.field.read(cx).text();
        is_compact_command(text)
            || (self.operator_offered() && is_operator_command(text))
            || (self.objectives_offered() && consume_objective_command(text).is_some())
    }

    fn run_leading_command(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.operator_offered() && is_operator_command(text) {
            self.field.update(cx, |field, cx| {
                field.take(cx);
            });
            if !self.operator_on() {
                self.turn_operator(true, cx);
            }
            return true;
        }
        if let Some(rest) = consume_objective_command(text).filter(|_| self.objectives_offered()) {
            self.objective_command(rest, cx);
            return true;
        }
        if is_compact_command(text) {
            if !self.send_state.harness.is_empty() && !can_compact(&self.send_state.harness) {
                self.file_notice = Some("Antigravity can’t compact this conversation.".into());
                cx.notify();
                return true;
            }
            if self.send_state_session().is_some() && !self.busy && !self.context.worktree_removed {
                self.compact(cx);
                self.field.update(cx, |field, cx| {
                    field.take(cx);
                });
            }
            return true;
        }
        let Some(rest) = self.draft_rest(text) else {
            return false;
        };
        if !rest.trim().is_empty() || !self.files.is_empty() {
            let text = self.menus.read(cx).outgoing(rest);
            self.save_draft(text, cx);
        }
        true
    }

    fn save_draft(&mut self, text: String, cx: &mut Context<Self>) {
        let session_id = self.send_state_session();
        let files = self.files.clone();
        let machine = self.machine.clone();
        self.uploading = true;
        self.file_notice = None;
        self.sync_lock(cx);
        cx.spawn(async move |composer, cx| {
            let attachments = if files.is_empty() {
                Ok(Vec::new())
            } else {
                composer_files::send_files(machine.clone(), files, cx).await
            };
            let saved = match (attachments, session_id) {
                (Ok(attachments), None) => {
                    let _gone = composer.update(cx, |composer, cx| {
                        composer.uploading = false;
                        composer.sync_lock(cx);
                        cx.emit(ComposerEvent::SaveDraft { text, attachments });
                    });
                    return;
                }
                (Ok(attachments), Some(session_id)) => {
                    let request = cx.update(|cx| {
                        machine.request::<SessionsDraft>(
                            SessionDraftParams {
                                session_id,
                                text,
                                attachments,
                                app: None,
                            },
                            cx,
                        )
                    });
                    request
                        .await
                        .map(|_| ())
                        .map_err(|error| format!("{DRAFT_FAILED}: {error}"))
                }
                (Err(problem), _) => Err(problem),
            };
            let _gone = composer.update(cx, |composer, cx| {
                composer.uploading = false;
                composer.sync_lock(cx);
                match saved {
                    Ok(()) => composer.saved_draft(cx),
                    Err(problem) => composer.file_notice = Some(problem),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn follow_draft(
        &mut self,
        project_id: Option<String>,
        cwd: String,
        harness: String,
        cx: &mut Context<Self>,
    ) {
        self.follow_draft_operator();
        self.follow_draft_objectives();
        self.follow_draft_workspace(cwd.clone(), cx);
        let save_draft = self.inbox.is_none() && self.note.is_none();
        self.offer_draft(save_draft);
        let gate = AppCommandGate {
            save_draft,
            objectives: self.objectives_offered(),
            operator: self.operator_offered(),
            compact: false,
        };
        self.menus
            .update(cx, |menus, cx| menus.set_commands(app_commands(gate), cx));
        let context = MenuContext {
            session_id: None,
            project_id,
            harness,
            project_cwd: cwd.clone(),
            execution_cwd: cwd,
        };
        self.menus
            .update(cx, |menus, cx| menus.set_context(context, cx));
    }

    pub(super) fn feed_menus(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().to_owned();
        let trigger = self.trigger.clone();
        self.menus
            .update(cx, |menus, cx| menus.follow_field(&text, trigger, cx));
    }

    fn insert_pick(&mut self, text: String, caret: usize, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| {
            field.set_text(text, cx);
            field.select(Selection::caret(caret), cx);
        });
    }

    pub(super) fn menus_open(&self, cx: &gpui::App) -> bool {
        self.menus.read(cx).is_open(cx)
    }

    fn menu_focus(&mut self, took: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(focus) = self.menus.update(cx, |menus, _| menus.take_focus()) {
            window.focus(&focus, cx);
        }
        took
    }

    pub(super) fn menus_step(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let took = self.menus.update(cx, |menus, cx| menus.step(forward, cx));
        self.menu_focus(took, window, cx)
    }

    pub(super) fn menus_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.runs_on_enter(cx) {
            self.menus.update(cx, |menus, cx| menus.dismiss(cx));
            return false;
        }
        let took = self.menus.update(cx, |menus, cx| menus.enter(cx));
        self.menu_focus(took, window, cx)
    }

    pub(super) fn menus_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let took = match key {
            "tab" => self.menus.update(cx, |menus, cx| menus.complete(cx)),
            "escape" => self.menus.update(cx, |menus, cx| menus.dismiss(cx)),
            "space" => {
                let field = self.field.read(cx);
                let caret = &field.selection().range;
                let at_end = caret.is_empty() && caret.end == field.text().encode_utf16().count();
                self.menus
                    .update(cx, |menus, cx| menus.open_on_space(at_end, cx))
            }
            _ => false,
        };
        self.menu_focus(took, window, cx)
    }

    pub(super) fn render_menus(&self, cx: &gpui::App) -> Option<AnyElement> {
        self.menus_open(cx).then(|| {
            gpui::deferred(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(relative(1.))
                    .mb(px(MENU_GAP))
                    .child(self.menus.clone()),
            )
            .into_any_element()
        })
    }
}

impl Composer {
    pub fn menus(&self) -> &Entity<ComposerMenus> {
        &self.menus
    }
}

pub fn append_composer_insert(draft: &str, text: &str) -> String {
    let block = text.replace("\r\n", "\n").replace('\r', "\n");
    let block = block.trim();
    if block.is_empty() {
        return draft.to_owned();
    }
    let separator = if draft.is_empty() || draft.ends_with("\n\n") {
        ""
    } else if draft.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{draft}{separator}{block}\n\n")
}
