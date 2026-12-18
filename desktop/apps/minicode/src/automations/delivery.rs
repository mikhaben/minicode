use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use minicode_connection::minicode_protocol::automations::{
    Automation, AutomationTargetState, AutomationWorkspaceMode,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::controls::{Segmented, SegmentedLook, Select};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::reveal_light::RevealLit;
use minicode_ui::type_scale::{PX_11, PX_12, TypeScaled};

use super::AutomationsView;
use super::editor::Editor;
use super::editor_view::{rows_box, section_title, select_look, settings_row};

pub const DELIVERY: &str = "Delivery";
pub const NEW_CHAT: &str = "New chat";
pub const SELECT_CHAT: &str = "Select chat";
pub const CHOOSE_CHAT: &str = "Choose chat";
pub const RUNS_IN: &str = "Runs in";
pub const WORKTREE_HINT: &str =
    "Each run adds a worktree. Settings \u{203a} Worktrees decides when they are removed.";
const ROW_X: f32 = 16.;
const ROW_Y: f32 = 10.;
const ROW_GAP: f32 = 16.;
const PICKS_GAP: f32 = 8.;
const HINT_TOP: f32 = 4.;
const GONE_ICON: f32 = 12.;

impl AutomationsView {
    fn chat_select(
        &self,
        editor: &Editor,
        automation: Option<&Automation>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let draft = &editor.draft;
        let mut options: Vec<(Option<String>, SharedString)> = (self.sources.chats)(&draft.cwd, cx)
            .into_iter()
            .map(|(id, title)| (Some(id), title.into()))
            .collect();
        let stored = automation
            .and_then(|row| row.target_session.as_ref())
            .filter(|target| Some(&target.session_id) == draft.target_session_id.as_ref());
        let mut gone = None;
        if let Some(target) = &draft.target_session_id
            && !options.iter().any(|(id, _)| id.as_ref() == Some(target))
        {
            let title = stored
                .and_then(|stored| stored.title.clone())
                .unwrap_or_else(|| target.clone());
            gone = stored
                .filter(|stored| stored.state != AutomationTargetState::Live)
                .map(|_| options.len());
            options.push((Some(target.clone()), title.into()));
        }
        if draft.target_session_id.is_none() {
            options.insert(0, (None, CHOOSE_CHAT.into()));
            gone = gone.map(|index| index + 1);
        }
        let view = cx.weak_entity();
        let mut select = Select::new(
            "automation-chat",
            SELECT_CHAT,
            options,
            draft.target_session_id.clone(),
            select_look(theme),
        )
        .on_change(move |chosen: &Option<String>, _, cx| {
            if let Some(chosen) = chosen.clone() {
                let _gone = view.update(cx, |view, cx| view.choose_chat(chosen, cx));
            }
        });
        if let Some(index) = gone {
            select = select.icon(
                index,
                Icon::new(HugeIcon::AlertCircle, px(GONE_ICON), theme.needs),
            );
        }
        select.into_any_element()
    }

    fn delivery_row(
        &self,
        editor: &Editor,
        automation: Option<&Automation>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.weak_entity();
        let segmented = Segmented::new(
            "automation-delivery",
            DELIVERY,
            vec![(false, NEW_CHAT.into()), (true, SELECT_CHAT.into())],
            editor.select_chat,
            SegmentedLook::minicode(theme),
        )
        .on_change(move |select: &bool, _, cx| {
            let select = *select;
            let _gone = view.update(cx, |view, cx| view.set_delivery(select, cx));
        });
        let chat = editor.select_chat.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(PICKS_GAP))
                .child(div().text_color(theme.text_faint).child("/"))
                .child(self.chat_select(editor, automation, theme, cx))
        });
        let lit = self.reveal_since().map(|since| RevealLit {
            since,
            accent: theme.accent,
        });
        div()
            .debug_selector(|| "automation-delivery-row".to_owned())
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(ROW_GAP))
            .px(px(ROW_X))
            .py(px(ROW_Y))
            .children(lit.map(|lit| lit.layer(RADIUS_DESKTOP.sm)))
            .child(
                div()
                    .text_step(PX_12)
                    .text_color(theme.text_secondary)
                    .child(DELIVERY),
            )
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(PICKS_GAP))
                    .child(segmented)
                    .child(editor.project.clone())
                    .children(chat),
            )
            .child(self.delivery_slot.probe())
            .into_any_element()
    }

    pub(super) fn run_section(
        &self,
        editor: &Editor,
        automation: Option<&Automation>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let draft = &editor.draft;
        let mut rows = vec![self.delivery_row(editor, automation, theme, cx)];
        if !editor.select_chat {
            let mut folders = vec![(String::new(), SharedString::from("None"))];
            let listed = (self.sources.folders)(&draft.cwd, cx);
            if !draft.session_folder_id.is_empty()
                && !listed.iter().any(|(id, _)| *id == draft.session_folder_id)
            {
                folders.push((draft.session_folder_id.clone(), "Removed folder".into()));
            }
            folders.splice(1..1, listed.into_iter().map(|(id, name)| (id, name.into())));
            let view = cx.weak_entity();
            rows.push(settings_row(
                "Session folder",
                None,
                Select::new(
                    "automation-session-folder",
                    "Session folder",
                    folders,
                    draft.session_folder_id.clone(),
                    select_look(theme),
                )
                .on_change(move |folder, _, cx| {
                    let folder = folder.clone();
                    let _gone = view.update(cx, |view, cx| {
                        view.edit(|draft| draft.session_folder_id = folder, cx)
                    });
                }),
                theme,
            ));
            let view = cx.weak_entity();
            rows.push(settings_row(
                "Conversation",
                None,
                Select::new(
                    "automation-conversation",
                    "Conversation",
                    vec![
                        (false, "Start fresh".into()),
                        (true, "Continue last".into()),
                    ],
                    draft.reuse_session,
                    select_look(theme),
                )
                .disabled(draft.workspace_mode == AutomationWorkspaceMode::Worktree)
                .on_change(move |reuse, _, cx| {
                    let reuse = *reuse;
                    let _gone = view.update(cx, |view, cx| {
                        view.edit(|draft| draft.reuse_session = reuse, cx)
                    });
                }),
                theme,
            ));
        }
        let mut modes = vec![
            (
                AutomationWorkspaceMode::Current,
                SharedString::from("Project folder"),
            ),
            (AutomationWorkspaceMode::Worktree, "Fresh worktree".into()),
        ];
        if draft.workspace_mode == AutomationWorkspaceMode::Existing {
            modes.push((
                AutomationWorkspaceMode::Existing,
                "Existing worktree".into(),
            ));
        }
        let view = cx.weak_entity();
        let fresh = draft.workspace_mode == AutomationWorkspaceMode::Worktree;
        rows.push(settings_row(
            RUNS_IN,
            None,
            div()
                .flex()
                .flex_col()
                .items_end()
                .child(
                    Select::new(
                        "automation-working-copy",
                        RUNS_IN,
                        modes,
                        draft.workspace_mode,
                        select_look(theme),
                    )
                    .on_change(move |mode, _, cx| {
                        let mode = *mode;
                        let _gone = view.update(cx, |view, cx| {
                            view.edit(
                                |draft| {
                                    draft.reuse_session = mode == AutomationWorkspaceMode::Current
                                        && draft.reuse_session;
                                    draft.workspace_mode = mode;
                                    draft.worktree_cwd.clear();
                                },
                                cx,
                            )
                        });
                    }),
                )
                .children(fresh.then(|| {
                    div()
                        .debug_selector(|| "automation-worktree-hint".to_owned())
                        .mt(px(HINT_TOP))
                        .text_step(PX_11)
                        .text_color(theme.text_faint)
                        .child(WORKTREE_HINT)
                })),
            theme,
        ));
        div()
            .debug_selector(|| "automation-run-section".to_owned())
            .child(section_title("Run", theme))
            .child(rows_box(rows, theme))
    }
}
