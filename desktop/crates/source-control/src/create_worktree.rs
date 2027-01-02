use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, Focusable,
    InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px,
};
use minicode_connection::minicode_protocol::git::{GitBranches, GitBranchesMethod, GitCwdParams};
use minicode_connection::minicode_protocol::worktrees::{
    Worktree, WorktreesCreate, WorktreesCreateParams, WorktreesProject, WorktreesProjectParams,
};
use minicode_display::paths::pretty_cwd;
use minicode_theme::MOTION;
use minicode_ui::a11y::Named;

use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{ButtonFocus, Reachable, minicode_outline};
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::popover::{Anchor, AnchorSlot, PopoverOptions};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::theme::theme;
use minicode_ui::{Button, HugeIcon};

use crate::problem;
use minicode_app_core::background::{self, Work, WorkId};
use minicode_app_core::machine::Machine;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TextStep, TypeScaled};
use minicode_ui::{InputLook, TextInput};

pub const CREATE_TITLE: &str = "Create worktree";
pub const HEAD_BASE: &str = "HEAD";

const GAP: f32 = 16.;
const LABEL_GAP: f32 = 6.;
const TEXT: TextStep = PX_12;
const SMALL_TEXT: TextStep = PX_11;
const FIELD_TEXT: TextStep = PX_13;
const FIELD_HEIGHT: f32 = 36.;
const FIELD_X: f32 = 10.;
const BUSY_ALPHA: f32 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Kind,
    Branch,
    Base,
}

impl Choice {
    fn index(self) -> usize {
        match self {
            Self::Kind => 0,
            Self::Branch => 1,
            Self::Base => 2,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Kind => "create-worktree-kind",
            Self::Branch => "create-worktree-branch",
            Self::Base => "create-worktree-base",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Kind => "Branch type",
            Self::Branch => "Existing branch",
            Self::Base => "Start from",
        }
    }
    fn search(self) -> &'static str {
        match self {
            Self::Kind => "Search branch types",
            Self::Branch => "Search branches",
            Self::Base => "Search references",
        }
    }
}

pub fn create_intro(project: &str) -> String {
    format!(
        "An independent working copy of {}. Existing uncommitted changes stay in their current working copy.",
        pretty_cwd(project)
    )
}

pub fn base_options(branches: Option<&GitBranches>) -> Vec<(String, String)> {
    let current = branches
        .and_then(|branches| branches.current.as_deref())
        .map_or_else(String::new, |current| format!(" ({current})"));
    std::iter::once((HEAD_BASE.to_owned(), format!("Current commit{current}")))
        .chain(branches.into_iter().flat_map(|branches| {
            branches.branches.iter().map(|branch| {
                let reference = match &branch.remote {
                    Some(remote) => format!("{remote}/{}", branch.name),
                    None => branch.name.clone(),
                };
                (reference.clone(), reference)
            })
        }))
        .collect()
}

pub fn local_branches(branches: Option<&GitBranches>) -> Vec<String> {
    branches
        .into_iter()
        .flat_map(|branches| &branches.branches)
        .filter(|branch| branch.remote.is_none())
        .map(|branch| branch.name.clone())
        .collect()
}

#[derive(Clone, Debug)]
pub enum CreateWorktreeEvent {
    Created(Worktree),
    Cancelled,
}

pub struct CreateWorktree {
    machine: Machine,
    cwd: String,
    base_cwd: String,
    default_root: Option<String>,
    name: Entity<Field>,
    existing: bool,
    branch: String,
    base: String,
    branches: Option<GitBranches>,
    busy: bool,
    error: Option<String>,
    focus: minicode_ui::modal::ModalFocus,
    _branches: Option<super::resource::Binding<GitBranches>>,
    _name: Subscription,
    choice: Option<Choice>,
    choice_focus: [ButtonFocus; 3],
    query: Entity<Field>,
    anchor: AnchorSlot,
    active: usize,
    choice_scroll: gpui::ScrollHandle,
    activity: minicode_ui::menu::picker::PickerActivity,
    _query: Subscription,
    work: Option<WorkId>,
    _release: Subscription,
}

impl EventEmitter<CreateWorktreeEvent> for CreateWorktree {}

impl CreateWorktree {
    pub fn new(
        machine: Machine,
        cwd: String,
        base_cwd: String,
        default_root: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("feature/my-task", cx);
            field.set_label("New branch name");
            field
        });
        window.focus(&name.read(cx).focus_handle(cx), cx);
        let name_events = cx.subscribe(&name, |dialog, _, event: &FieldEvent, cx| match event {
            FieldEvent::Submit => dialog.confirm(cx),
            _ => cx.notify(),
        });
        let query = cx.new(|cx| Field::new(FieldKind::SingleLine, cx));
        let query_events = cx.subscribe_in(
            &query,
            window,
            |dialog, _, event: &FieldEvent, window, cx| {
                match event {
                    FieldEvent::Changed => {
                        dialog.active = 0;
                        dialog.choice_scroll.scroll_to_item(0);
                    }
                    FieldEvent::Submit => dialog.choose_active(window, cx),
                    _ => {}
                }
                cx.notify();
            },
        );
        let source = super::resource::method::<GitBranchesMethod>(
            &machine,
            &base_cwd,
            GitCwdParams {
                cwd: base_cwd.clone(),
            },
            cx,
        );
        let branches = source.read(cx).snapshot.data.clone();
        let mut dialog = Self {
            machine,
            cwd,
            base_cwd,
            default_root,
            name,
            existing: false,
            branch: String::new(),
            base: HEAD_BASE.to_owned(),
            branches,
            busy: false,
            error: None,
            focus: minicode_ui::modal::ModalFocus::new(cx),
            _branches: None,
            _name: name_events,
            choice: None,
            choice_focus: std::array::from_fn(|_| ButtonFocus::new(cx)),
            query,
            anchor: AnchorSlot::default(),
            active: 0,
            choice_scroll: gpui::ScrollHandle::new(),
            activity: Default::default(),
            _query: query_events,
            work: None,
            _release: cx.on_release(|dialog: &mut Self, cx| {
                if let Some(work) = dialog.work {
                    background::reveal(work, cx);
                }
            }),
        };
        super::resource::follow(
            &mut dialog._branches,
            source,
            |dialog, snapshot, cx| {
                dialog.branches = snapshot.data.clone();
                cx.notify();
            },
            cx,
        );
        dialog
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_name(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.existing {
            self.branch = name.to_owned();
        } else {
            self.name.update(cx, |field, cx| field.set_text(name, cx));
        }
        cx.notify();
    }

    pub fn set_existing(&mut self, existing: bool, cx: &mut Context<Self>) {
        self.existing = existing;
        self.branch.clear();
        self.name.update(cx, |field, cx| field.set_text("", cx));
        cx.notify();
    }

    pub fn set_base(&mut self, base: &str, cx: &mut Context<Self>) {
        self.base = base.to_owned();
        cx.notify();
    }

    fn typed(&self, cx: &App) -> String {
        if self.existing {
            self.branch.trim().to_owned()
        } else {
            self.name.read(cx).text().trim().to_owned()
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(CreateWorktreeEvent::Cancelled);
    }

    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        let branch = self.typed(cx);
        if self.busy || branch.is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        let (machine, cwd) = (self.machine.clone(), self.base_cwd.clone());
        let (base, existing) = (self.base.clone(), self.existing);
        let work = background::start(
            Work::new(format!("Creating worktree {branch}")).in_dialog(),
            cx,
        );
        self.work = Some(work);
        let (created_in, listed_in, name) =
            (self.machine.clone(), self.cwd.clone(), branch.clone());
        cx.spawn(async move |dialog, cx| {
            let result = async {
                let project = cx.update(|cx| {
                    machine.request::<WorktreesProject>(
                        WorktreesProjectParams { cwd: cwd.clone() },
                        cx,
                    )
                });
                let project_id = project.await.map_err(problem)?.project_id;
                let task = cx.update(|cx| {
                    machine.request::<WorktreesCreate>(
                        WorktreesCreateParams {
                            project_id,
                            branch,
                            base: Some(base),
                            existing: Some(existing),
                            cwd: Some(cwd),
                            app: None,
                        },
                        cx,
                    )
                });
                task.await.map_err(problem)
            }
            .await;
            cx.update(|cx| match &result {
                Ok(_) => {
                    background::finish(work, format!("Created worktree {name}"), cx);
                    super::resource::refresh(&created_in, &listed_in, false, cx);
                }
                Err(error) => background::fail(
                    work,
                    format!("Couldn’t create worktree {name}"),
                    error.clone(),
                    cx,
                ),
            });
            let _gone = dialog.update(cx, |dialog, cx| {
                dialog.busy = false;
                dialog.work = None;
                match result {
                    Ok(created) => {
                        cx.emit(CreateWorktreeEvent::Created(created.worktree));
                    }
                    Err(error) => dialog.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn options(&self, choice: Choice) -> Vec<(String, String)> {
        match choice {
            Choice::Kind => vec![
                ("new".into(), "Create a new branch".into()),
                ("existing".into(), "Use an existing local branch".into()),
            ],
            Choice::Branch => local_branches(self.branches.as_ref())
                .into_iter()
                .map(|branch| (branch.clone(), branch))
                .collect(),
            Choice::Base => base_options(self.branches.as_ref()),
        }
    }

    fn filtered(&self, cx: &App) -> Vec<(String, String)> {
        let query = self.query.read(cx).text().trim().to_lowercase();
        self.choice
            .map(|choice| {
                self.options(choice)
                    .into_iter()
                    .filter(|(value, label)| {
                        format!("{value} {label}").to_lowercase().contains(&query)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn choose(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.choice.take();
        match chosen {
            Some(Choice::Kind) => self.set_existing(value == "existing", cx),
            Some(Choice::Branch) => self.set_name(value, cx),
            Some(Choice::Base) => self.set_base(value, cx),
            None => {}
        }
        if chosen == Some(Choice::Kind) && !self.existing {
            window.focus(&self.name.focus_handle(cx), cx);
        } else if let Some(chosen) = chosen {
            self.choice_focus[chosen.index()].focus(window, cx);
        }
        cx.notify();
    }

    fn choose_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((value, _)) = self.filtered(cx).get(self.active).cloned() {
            self.choose(&value, window, cx);
        }
    }

    fn choice_control(&self, choice: Choice, cx: &mut Context<Self>) -> AnyElement {
        let value = match choice {
            Choice::Kind => {
                if self.existing {
                    "existing"
                } else {
                    "new"
                }
            }
            Choice::Branch => &self.branch,
            Choice::Base => &self.base,
        };
        let label = self
            .options(choice)
            .into_iter()
            .find(|(id, _)| id == value)
            .map(|(_, label)| label)
            .unwrap_or_else(|| "Choose a branch…".into());
        div()
            .relative()
            .when(self.choice == Some(choice), |control| {
                control.child(self.anchor.probe())
            })
            .child(
                Button::secondary(choice.id(), label)
                    .focus(&self.choice_focus[choice.index()])
                    .name(choice.label())
                    .trailing(HugeIcon::ChevronDown)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |dialog, event, window, cx| {
                        dialog.activity.from_click(event);
                        dialog.choice = Some(choice);
                        dialog.active = 0;
                        dialog.choice_scroll.scroll_to_item(0);
                        dialog.query.update(cx, |field, cx| {
                            field.set_text("", cx);
                            field.set_label(choice.search());
                            field.set_placeholder(choice.search(), cx);
                        });
                        window.focus(&dialog.query.focus_handle(cx), cx);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn choices(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use minicode_ui::menu::picker::{
            PickerList, picker_empty, picker_line, picker_panel, picker_popover, picker_search_over,
        };
        let choice = self.choice?;
        let colors = *theme(cx);
        let rows = self.filtered(cx);
        let selected = match choice {
            Choice::Kind => {
                if self.existing {
                    "existing"
                } else {
                    "new"
                }
            }
            Choice::Branch => &self.branch,
            Choice::Base => &self.base,
        }
        .to_owned();
        let keys = rows
            .iter()
            .map(|(value, _)| gpui::SharedString::from(value.clone()))
            .collect();
        let owner = cx.weak_entity();
        let list = if rows.is_empty() {
            picker_panel()
                .id("worktree-choice-list")
                .named(gpui::Role::ListBox, choice.label())
                .child(picker_empty("No branches found", &colors))
                .into_any_element()
        } else {
            PickerList::new(
                "worktree-choice-list",
                keys,
                Some(self.active),
                px(30.),
                move |index, _, cx| {
                    owner
                        .update(cx, |dialog, cx| {
                            let (value, label) = rows[index].clone();
                            picker_line(
                                gpui::SharedString::from(format!("worktree-choice-{index}")),
                                gpui::Role::ListBoxOption,
                                minicode_ui::Icon::new(
                                    HugeIcon::GitBranch,
                                    px(16.),
                                    colors.text_tertiary,
                                ),
                                label,
                                value == selected,
                                dialog.activity.lit(dialog.active == index),
                                &colors,
                            )
                            .aria_selected(value == selected)
                            .reachable(minicode_outline(&colors))
                            .on_hover(cx.listener(move |dialog, over: &bool, _, cx| {
                                if *over && (dialog.activity.pointer() || dialog.active != index) {
                                    dialog.active = index;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |dialog, _, window, cx| {
                                dialog.choose(&value, window, cx)
                            }))
                            .into_any_element()
                        })
                        .unwrap_or_else(|_| div().into_any_element())
                },
            )
            .named(gpui::Role::ListBox, choice.label())
            .track_scroll(&self.choice_scroll)
            .into_any_element()
        };
        let content = div()
            .flex()
            .flex_col()
            .min_h_0()
            .child(picker_search_over(
                self.options(choice).len(),
                self.query.clone(),
                &colors,
                cx,
            ))
            .child(div().flex().flex_col().max_h(px(240.)).child(list))
            .on_key_down(cx.listener(|dialog, event: &gpui::KeyDownEvent, _, cx| {
                let count = dialog.filtered(cx).len();
                if count > 0 && matches!(event.keystroke.key.as_str(), "up" | "down") {
                    dialog.active = if event.keystroke.key == "down" {
                        (dialog.active + 1) % count
                    } else {
                        (dialog.active + count - 1) % count
                    };
                    dialog.activity.navigation();
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        let weak = cx.weak_entity();
        Some(
            picker_popover("worktree-choices", Anchor::Slot(self.anchor.clone()))
                .options(PopoverOptions {
                    width: Some(px(300.)),
                    ..Default::default()
                })
                .on_dismiss(move |reason, window, cx| {
                    let _ = weak.update(cx, |dialog, cx| {
                        if matches!(reason, minicode_ui::popover::Dismiss::Escape)
                            && let Some(choice) = dialog.choice
                        {
                            dialog.choice_focus[choice.index()].focus(window, cx);
                        }
                        dialog.choice = None;
                        cx.notify();
                    });
                })
                .child(content)
                .into_any_element(),
        )
    }
}

impl Render for CreateWorktree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let entity = cx.entity().downgrade();
        let dismiss = {
            let entity = entity.clone();
            move |_: &mut Window, cx: &mut App| {
                let _gone = entity.update(cx, |dialog, cx| dialog.cancel(cx));
            }
        };
        let modal = Modal {
            id: "create-worktree".into(),
            scrim: theme.scrim,
            ease: MOTION.ease,
            motion: Motion::Lift,
            blur: None,
            phase: Phase::Entering,
            opening: 0,
        };
        let busy = self.busy;
        let ready = !self.typed(cx).is_empty() && !busy;
        let cancel = Button::ghost(
            "create-worktree-cancel",
            if busy { "Close" } else { "Cancel" },
        )
        .on_click(cx.listener(|dialog, _: &ClickEvent, _, cx| dialog.cancel(cx)));
        let confirm = Button::primary("create-worktree-confirm", CREATE_TITLE)
            .loading(busy)
            .disabled(!ready)
            .on_click(cx.listener(|dialog, _: &ClickEvent, _, cx| dialog.confirm(cx)));
        let label = |text: &'static str| {
            div()
                .text_step(TEXT)
                .text_color(theme.text_secondary)
                .child(text)
        };
        let kind = self.choice_control(Choice::Kind, cx);
        let name: AnyElement = if self.existing {
            self.choice_control(Choice::Branch, cx)
        } else {
            div()
                .when(busy, |field| field.opacity(BUSY_ALPHA))
                .child(TextInput::new(
                    "create-worktree-name",
                    self.name.clone(),
                    InputLook::minicode(&theme)
                        .height(px(FIELD_HEIGHT))
                        .padding_x(px(FIELD_X))
                        .fill(theme.bg)
                        .text(FIELD_TEXT),
                ))
                .into_any_element()
        };
        let base = (!self.existing).then(|| self.choice_control(Choice::Base, cx));
        let field = |title: &'static str, control: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(LABEL_GAP))
                .child(label(title))
                .child(control)
        };
        StepDialog::new(
            "create-worktree",
            CREATE_TITLE,
            Vec::new(),
            0,
            DialogLook::minicode(&theme, 1.),
            modal,
            &self.focus,
            dismiss,
        )
        .back(cancel)
        .next(confirm)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(GAP))
                .child(
                    div()
                        .text_step(TEXT)
                        .text_color(theme.text_tertiary)
                        .child(create_intro(&self.cwd)),
                )
                .child(field("Branch", kind))
                .child(field(
                    if self.existing {
                        "Existing branch"
                    } else {
                        "New branch name"
                    },
                    name,
                ))
                .children(base.map(|base| field("Start from", base)))
                .children(self.default_root.as_deref().map(|root| {
                    div()
                        .text_step(SMALL_TEXT)
                        .text_color(theme.text_faint)
                        .child(format!("Created in {}", pretty_cwd(root)))
                }))
                .children(self.error.clone().map(|error| {
                    div()
                        .id("create-worktree-error")
                        .role(gpui::Role::Alert)
                        .text_step(TEXT)
                        .text_color(theme.failed)
                        .child(error)
                })),
        )
        .children(self.choices(cx))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[gpui::test]
    fn branch_selectors_search_and_submit_the_selected_existing_branch(
        cx: &mut gpui::TestAppContext,
    ) {
        use minicode_app_core::testing::controls::{click, click_role};
        use minicode_app_core::testing::{MachineFixture as Fixture, until};
        let fixture = Fixture::new(cx);
        cx.update(minicode_ui::field::bind_keys);
        cx.update(minicode_ui::locator::start_locating);
        let (dialog, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            CreateWorktree::new(
                fixture.machine.clone(),
                "/Users/demo/code/minicode".into(),
                "/Users/demo/code/minicode".into(),
                None,
                window,
                cx,
            )
        });
        cx.simulate_a11y_activation();
        until(cx, "branches loaded", |cx| {
            dialog.read(cx).branches.is_some()
        });
        dialog.update(cx, |dialog, cx| {
            let mut branches = vec![json!({"name":"main","current":true})];
            branches.extend(
                (0..20).map(|index| json!({"name":format!("feature-{index}"),"current":false})),
            );
            dialog.branches = Some(
                serde_json::from_value(
                    json!({"current":"main","detached":false,"branches":branches}),
                )
                .expect("overflowing branch fixture"),
            );
            cx.notify();
        });
        click(cx, "Branch type");
        assert!(
            cx.debug_bounds("picker-search").is_none(),
            "two branch types need no search"
        );
        cx.simulate_keystrokes("down enter");
        click(cx, "Existing branch");
        for _ in 0..16 {
            cx.simulate_keystrokes("down");
        }
        minicode_launch::testing::render_frame(cx);
        assert!(
            dialog.read_with(cx, |dialog, _| dialog.choice_scroll.offset().y < px(0.)),
            "keyboard selection scrolls an overflowing branch list"
        );
        click(cx, "Search branches");
        cx.simulate_input("main");
        cx.simulate_keystrokes("enter");
        click_role(cx, "Button", "Create worktree");
        until(cx, "create routed", |_| {
            !fixture.calls("worktrees.create").is_empty()
        });
        let calls = fixture.calls("worktrees.create");
        assert_eq!(calls[0]["params"]["branch"], "main");
        assert_eq!(calls[0]["params"]["existing"], true);
    }

    #[gpui::test]
    fn selecting_a_new_worktree_branch_returns_typing_to_its_name(cx: &mut gpui::TestAppContext) {
        use minicode_app_core::testing::controls::click;
        use minicode_app_core::testing::{MachineFixture as Fixture, until};
        let fixture = Fixture::new(cx);
        cx.update(minicode_ui::field::bind_keys);
        let (dialog, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            CreateWorktree::new(
                fixture.machine.clone(),
                "/Users/demo/code/minicode".into(),
                "/Users/demo/code/minicode".into(),
                None,
                window,
                cx,
            )
        });
        cx.simulate_a11y_activation();
        until(cx, "branches loaded", |cx| {
            dialog.read(cx).branches.is_some()
        });
        click(cx, "Branch type");
        click(cx, "Use an existing local branch");
        assert!(dialog.read_with(cx, |dialog, _| dialog.existing));
        assert_eq!(
            cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
                .and_then(|tree| tree.focused())
                .map(|control| control.name),
            Some("Branch type".into())
        );
        click(cx, "Branch type");
        click(cx, "Create a new branch");
        assert!(!dialog.read_with(cx, |dialog, _| dialog.existing));
        cx.simulate_input("feature/typed");
        assert_eq!(
            dialog.read_with(cx, |dialog, cx| dialog.name.read(cx).text().to_owned()),
            "feature/typed"
        );
        assert!(fixture.calls("worktrees.create").is_empty());
    }

    #[gpui::test]
    fn worktree_base_search_accepts_head_and_selection_and_escape_restore_its_trigger(
        cx: &mut gpui::TestAppContext,
    ) {
        use minicode_app_core::testing::controls::click;
        use minicode_app_core::testing::{MachineFixture as Fixture, until};
        let fixture = Fixture::new(cx);
        cx.update(minicode_ui::field::bind_keys);
        let (dialog, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            CreateWorktree::new(
                fixture.machine.clone(),
                "/Users/demo/code/minicode".into(),
                "/Users/demo/code/minicode".into(),
                None,
                window,
                cx,
            )
        });
        cx.simulate_a11y_activation();
        until(cx, "branches loaded", |cx| {
            dialog.read(cx).branches.is_some()
        });
        dialog.update(cx, |dialog, cx| {
            let mut branches = vec![json!({"name":"main","current":true})];
            branches.extend(
                (0..20).map(|index| json!({"name":format!("feature-{index}"),"current":false})),
            );
            dialog.branches = Some(
                serde_json::from_value(
                    json!({"current":"main","detached":false,"branches":branches}),
                )
                .expect("overflowing branch fixture"),
            );
            cx.notify();
        });
        click(cx, "Start from");
        cx.simulate_input("HEAD");
        cx.simulate_keystrokes("enter");
        dialog.read_with(cx, |dialog, _| {
            assert!(
                dialog.choice.is_none(),
                "HEAD selects the current-commit option"
            );
            assert_eq!(dialog.base, HEAD_BASE);
        });
        assert_eq!(
            cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
                .and_then(|tree| tree.focused())
                .map(|control| control.name),
            Some("Start from".into())
        );
        click(cx, "Start from");
        cx.simulate_keystrokes("escape");
        assert!(dialog.read_with(cx, |dialog, _| dialog.choice.is_none()));
        assert_eq!(
            cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
                .and_then(|tree| tree.focused())
                .map(|control| control.name),
            Some("Start from".into())
        );
        assert!(fixture.calls("worktrees.create").is_empty());
    }

    #[test]
    fn start_from_offers_the_current_commit_then_every_local_and_remote_ref() {
        let branches: GitBranches = serde_json::from_value(json!({
            "current": "main", "detached": false, "branches": [
                { "name": "main", "current": true },
                { "name": "main", "current": false, "remote": "origin" }
            ]
        }))
        .expect("synthetic branches");
        let values: Vec<(String, String)> = base_options(Some(&branches));
        assert_eq!(
            values,
            [
                ("HEAD".to_owned(), "Current commit (main)".to_owned()),
                ("main".to_owned(), "main".to_owned()),
                ("origin/main".to_owned(), "origin/main".to_owned()),
            ]
        );
        assert_eq!(local_branches(Some(&branches)), ["main"]);
        assert_eq!(base_options(None)[0].1, "Current commit");
    }
}
