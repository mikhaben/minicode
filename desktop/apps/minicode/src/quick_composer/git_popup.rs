use std::rc::Rc;

use gpui::{
    App, AppContext, Bounds, Context, Entity, EventEmitter, IntoElement, ParentElement, Pixels,
    Render, Styled, Subscription, Task, Window, WindowBackgroundAppearance, WindowBounds,
    WindowHandle, WindowKind, WindowOptions, div, point, prelude::*, px, size,
};
use minicode_connection::minicode_protocol::sessions::WorkspaceMode;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::AnchorSlot;
use minicode_ui::theme::theme;
use minicode_ui::type_scale::TypeScaled;

use super::workspace::{GitKind, QuickWorkspace};
use crate::machine::Machine;
use minicode_source_control::branch_picker::{BranchPicker, BranchPickerEvent};
use minicode_source_control::workspace_picker::{Surface, WorkspacePicker, WorkspacePickerEvent};

pub const WIDTH: f32 = 320.;
const MAX_HEIGHT: f32 = 520.;
const INITIAL_HEIGHT: f32 = 1.;
const ANCHOR_GAP: f32 = 6.;
const CARD_TINT: f32 = 0.45;
const FIT_TOLERANCE: f32 = 0.5;

#[derive(Clone, Debug, PartialEq)]
pub enum QuickGitEvent {
    Finished(Option<QuickWorkspace>),
    Blurred,
}

enum Content {
    Workspace(Entity<WorkspacePicker>),
    Branch(Entity<BranchPicker>),
}

pub struct QuickGit {
    content: Content,
    card: AnchorSlot,
    _events: Subscription,
    _activation: Subscription,
}

impl EventEmitter<QuickGitEvent> for QuickGit {}

pub fn popup_bounds(
    panel: Bounds<Pixels>,
    anchor: Bounds<Pixels>,
    screen: Bounds<Pixels>,
    height: Pixels,
) -> Bounds<Pixels> {
    let width = px(WIDTH).min(screen.size.width);
    let height = height
        .clamp(px(INITIAL_HEIGHT), px(MAX_HEIGHT))
        .min(screen.size.height);
    let x = (panel.origin.x + anchor.origin.x)
        .clamp(screen.origin.x, screen.origin.x + screen.size.width - width);
    let trigger_top = panel.origin.y + anchor.origin.y;
    let below = trigger_top + anchor.size.height + px(ANCHOR_GAP);
    let y = if below + height <= screen.origin.y + screen.size.height {
        below
    } else {
        trigger_top - px(ANCHOR_GAP) - height
    };
    let y = y.clamp(
        screen.origin.y,
        screen.origin.y + screen.size.height - height,
    );
    Bounds::new(point(x, y), size(width, height))
}

impl QuickGit {
    pub fn new(
        kind: GitKind,
        machine: Machine,
        cwd: String,
        choice: QuickWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let checkout = choice.checkout(&cwd).to_owned();
        let (content, events) = match kind {
            GitKind::Branch => {
                let picker = cx.new(|cx| {
                    let mut picker = BranchPicker::new(machine, checkout, cx);
                    picker.set_worktree(choice.in_worktree(), cx);
                    picker
                });
                picker.update(cx, |picker, cx| picker.open_inline(window, cx));
                let kept = choice.clone();
                let events =
                    cx.subscribe(
                        &picker,
                        move |_, _, event: &BranchPickerEvent, cx| match event {
                            BranchPickerEvent::Changed => {
                                cx.emit(QuickGitEvent::Finished(Some(kept.clone())));
                            }
                            BranchPickerEvent::Closed => cx.emit(QuickGitEvent::Finished(None)),
                            BranchPickerEvent::OpenChanged(_) => {}
                        },
                    );
                (Content::Branch(picker), events)
            }
            GitKind::Workspace | GitKind::Base => {
                let this = cx.weak_entity();
                let picker = cx.new(|cx| {
                    let mut picker = WorkspacePicker::new(
                        machine,
                        checkout,
                        choice.mode,
                        choice.base.clone(),
                        cx,
                    );
                    picker.select_worktrees_with(Rc::new(move |tree, cx| {
                        let picked = QuickWorkspace {
                            mode: WorkspaceMode::Current,
                            base: None,
                            tree: Some(tree),
                        };
                        let _gone = this.update(cx, |_, cx| {
                            cx.emit(QuickGitEvent::Finished(Some(picked)));
                        });
                        Task::ready(Ok(()))
                    }));
                    picker
                });
                let surface = if kind == GitKind::Base {
                    Surface::Base
                } else {
                    Surface::Mode
                };
                picker.update(cx, |picker, cx| picker.open_inline(surface, window, cx));
                let kept = choice;
                let events =
                    cx.subscribe(&picker, move |_, _, event: &WorkspacePickerEvent, cx| {
                        let finished = match event {
                            WorkspacePickerEvent::ModeChanged { mode, base } => {
                                Some(Some(QuickWorkspace {
                                    mode: *mode,
                                    base: base.clone(),
                                    tree: None,
                                }))
                            }
                            WorkspacePickerEvent::BaseChanged(base) => Some(Some(QuickWorkspace {
                                base: Some(base.clone()),
                                ..kept.clone()
                            })),
                            WorkspacePickerEvent::Closed => Some(None),
                            WorkspacePickerEvent::OpenSettings
                            | WorkspacePickerEvent::OpenChanged(_) => None,
                        };
                        if let Some(choice) = finished {
                            cx.emit(QuickGitEvent::Finished(choice));
                        }
                    });
                (Content::Workspace(picker), events)
            }
        };
        let activation = cx.observe_window_activation(window, |_, window, cx| {
            if !window.is_window_active() {
                cx.emit(QuickGitEvent::Blurred);
            }
        });
        Self {
            content,
            card: AnchorSlot::default(),
            _events: events,
            _activation: activation,
        }
    }

    pub fn workspace_picker(&self) -> Option<Entity<WorkspacePicker>> {
        match &self.content {
            Content::Workspace(picker) => Some(picker.clone()),
            Content::Branch(_) => None,
        }
    }

    fn fit(&self, window: &mut Window, cx: &mut Context<Self>) {
        if minicode_ui::screenshot::capturing(cx) {
            return;
        }
        let Some(card) = self.card.bounds() else {
            return;
        };
        let height = card.size.height.min(px(MAX_HEIGHT));
        if (window.bounds().size.height - height).abs() <= px(FIT_TOLERANCE) {
            return;
        }
        cx.defer_in(window, move |_, window, _| {
            minicode_platform::fit_keeping_top(window, size(px(WIDTH), height));
        });
    }
}

impl Render for QuickGit {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        self.fit(window, cx);
        let content = match &self.content {
            Content::Workspace(picker) => picker.clone().into_any_element(),
            Content::Branch(picker) => picker.clone().into_any_element(),
        };
        div().root_type().size_full().flex().flex_col().child(
            div()
                .id("quick-git")
                .debug_selector(|| "quick-git".to_owned())
                .relative()
                .children(minicode_ui::locator::surface(
                    cx,
                    "quick-git",
                    "Quick Composer git popup",
                ))
                .flex()
                .flex_col()
                .flex_none()
                .w_full()
                .max_h(px(MAX_HEIGHT))
                .overflow_y_scroll()
                .rounded(RADIUS_DESKTOP.lg)
                .border_1()
                .border_color(theme.stroke_control)
                .bg(theme.bg.opacity(CARD_TINT))
                .text_color(theme.text)
                .child(self.card.probe())
                .child(content),
        )
    }
}

pub fn open(
    kind: GitKind,
    machine: Machine,
    cwd: String,
    choice: QuickWorkspace,
    bounds: Bounds<Pixels>,
    cx: &mut App,
) -> Result<WindowHandle<QuickGit>, String> {
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: true,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Blurred,
            ..WindowOptions::default()
        },
        move |window, cx| {
            minicode_platform::round_backdrop(window, RADIUS_DESKTOP.lg);
            cx.new(|cx| QuickGit::new(kind, machine, cwd, choice, window, cx))
        },
    )
    .map_err(|error| format!("Could not open the git menu: {error}"))
}

pub fn initial_height() -> Pixels {
    px(INITIAL_HEIGHT)
}
