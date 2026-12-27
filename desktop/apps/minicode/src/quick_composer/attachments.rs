use minicode_ui::menu::picker::PickerRowState;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, IntoElement, MouseButton, ParentElement, PathPromptOptions, Role,
    Styled, Task, Window, div, prelude::*, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::draft_files::{DraftFile, PlayFile, gallery};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{Align, Side};
use minicode_ui::tooltip::tooltip;
use minicode_ui::viewer::{Viewing, viewer};
use minicode_ui::{Anchor, PopoverOptions};

use super::{Picker, QuickComposer};
use crate::composer_files::{self, FileAction};
use crate::photos::viewer_look;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::type_scale::{PX_14, TextStep, TypeScaled};

pub const ADD_ATTACHMENT: &str = "Add attachment";
pub const ATTACH_TITLE: &str = "Attach files or take a screenshot";
pub const CHOOSE_FILES: &str = "Choose files…";
pub const TAKE_SCREENSHOT: &str = "Take screenshot…";
pub const ADDING: &str = "Adding attachment…";
pub const DROP_TO_ATTACH: &str = "Drop to attach";
const PLUS: f32 = 26.;
const PLUS_ICON: f32 = 14.;
const PLUS_STROKE: f32 = 1.5;
const MENU_WIDTH: f32 = 220.;
const MENU_GAP: f32 = 4.;
const MENU_PAD: f32 = 4.;
const CHIPS_X: f32 = 20.;
const CHIPS_TOP: f32 = 16.;
const CHIPS_BOTTOM: f32 = 4.;
const CHIPS_GAP: f32 = 6.;
const CHIPS_MAX: f32 = 112.;
const DROP_TEXT: TextStep = PX_14;
const DROP_LINE: f32 = 0.6;
const DROP_FILL: f32 = 0.9;
const DISABLED: f32 = 0.4;

pub type CaptureScreen = Rc<dyn Fn(&mut App) -> Task<Result<Option<DraftFile>, String>>>;

impl QuickComposer {
    pub fn files(&self) -> &[DraftFile] {
        &self.files
    }

    pub fn is_adding(&self) -> bool {
        self.adding
    }

    fn can_collect(&self) -> bool {
        !self.adding
    }

    pub fn add_files(&mut self, incoming: Vec<DraftFile>, cx: &mut Context<Self>) {
        if incoming.is_empty() || !self.can_collect() {
            return;
        }
        let local = self
            .project()
            .and_then(|project| (self.host.machine)(project.env.as_deref(), cx))
            .is_some_and(|machine| machine.id == minicode_connection::machines::MachineId::local());
        self.error = composer_files::add_files(
            &mut self.files,
            incoming,
            local,
            cx,
            |quick| &mut quick.files,
            |quick, error| quick.error = Some(error),
        );
        cx.notify();
    }

    fn remove_file(&mut self, id: &str, cx: &mut Context<Self>) {
        self.files.retain(|file| file.id != id);
        cx.notify();
    }

    pub fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_picker(window, cx);
        if !self.can_collect() {
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |quick, cx| {
            let picked = picked.await;
            let _gone = quick.update_in(cx, |quick, window, cx| {
                match picked {
                    Ok(Ok(Some(paths))) => {
                        let files = paths
                            .iter()
                            .filter_map(|path| DraftFile::from_entry(path))
                            .collect();
                        quick.add_files(files, cx);
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => quick.error = Some(error.to_string()),
                    Err(error) => quick.error = Some(error.to_string()),
                }
                quick.focus_prompt(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn take_screenshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_picker(window, cx);
        if !self.can_collect() {
            return;
        }
        self.adding = true;
        self.error = None;
        cx.notify();
        let capture = (self.host.capture)(cx);
        cx.spawn(async move |quick, cx| {
            let captured = capture.await;
            let _gone = quick.update(cx, |quick, cx| {
                quick.adding = false;
                match captured {
                    Ok(Some(file)) => quick.add_files(vec![file], cx),
                    Ok(None) => {}
                    Err(error) => quick.error = Some(error),
                }
                if let Some(pasted) = quick.queued_paste.take() {
                    quick.add_files(pasted, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) -> bool {
        let (files, text) = crate::composer_files::pasted(cx);
        if files.is_empty() {
            return false;
        }
        if self.can_collect() {
            self.add_files(files, cx);
        } else if self.queued_paste.is_none() {
            self.queued_paste = Some(files);
            cx.notify();
        }
        if let Some(text) = text {
            self.prompt
                .update(cx, |field, cx| field.insert_text(&text, cx));
        }
        true
    }

    pub(super) fn drop_paths(&mut self, paths: &gpui::ExternalPaths, cx: &mut Context<Self>) {
        self.add_files(crate::composer_files::dropped_files(paths), cx);
    }

    fn play_file(&self, cx: &mut Context<Self>) -> PlayFile {
        let quick = cx.weak_entity();
        Rc::new(move |file, _, cx| {
            let quick = quick.clone();
            let failed: crate::video::Failed = Rc::new(move |reason, cx| {
                let _gone = quick.update(cx, |quick, cx| {
                    quick.error = Some(reason);
                    cx.notify();
                });
            });
            crate::video::play_local_draft(file, failed, cx);
        })
    }

    fn open_photo(&mut self, file: &DraftFile, window: &mut Window, cx: &mut Context<Self>) {
        let play = self.play_file(cx);
        let Some(gallery) = gallery(&self.files, &file.id, Some(&play)) else {
            return;
        };
        self.viewing = Some(Viewing::new(gallery, cx.background_executor().now()));
        self.viewer_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.viewing = None;
        self.focus_prompt(window, cx);
        cx.notify();
    }

    pub(super) fn plus_button(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let open = self.picker == Some(Picker::Attachments);
        let enabled = self.can_collect();
        let (hover, ink) = (theme.fill_hover, theme.text);
        div()
            .relative()
            .flex_none()
            .child(self.plus_anchor.probe())
            .child(
                div()
                    .id("quick-plus")
                    .relative()
                    .children(minicode_ui::locator::locator(
                        cx,
                        if enabled {
                            minicode_ui::locator::Target::Press
                        } else {
                            minicode_ui::locator::Target::Surface
                        },
                        Some("quick-plus".into()),
                        ADD_ATTACHMENT.into(),
                    ))
                    .debug_selector(|| "quick-plus".to_owned())
                    .group("quick-plus")
                    .named(Role::Button, ADD_ATTACHMENT)
                    .when(enabled, |button| button.reachable(minicode_outline(theme)))
                    .tooltip(tooltip(ATTACH_TITLE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(PLUS))
                    .rounded(RADIUS_DESKTOP.sm)
                    .when(open, |button| button.bg(theme.fill_selected))
                    .when(!enabled, |button| button.opacity(DISABLED))
                    .when(enabled && !open, |button| {
                        button.hover(move |button| button.bg(hover))
                    })
                    .when(enabled, |button| {
                        button
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.prevent_default()
                            })
                            .on_click(cx.listener(|quick, _, window, cx| {
                                quick.open_picker(Picker::Attachments, window, cx);
                            }))
                    })
                    .child(
                        Icon::new(
                            HugeIcon::Plus,
                            px(PLUS_ICON),
                            if open { ink } else { theme.text_secondary },
                        )
                        .stroke(PLUS_STROKE)
                        .group_hover_color("quick-plus", ink),
                    ),
            )
    }

    fn menu_row(
        &self,
        id: &'static str,
        icon: HugeIcon,
        label: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
        act: fn(&mut Self, &mut Window, &mut Context<Self>),
    ) -> impl IntoElement + use<> {
        let enabled = !self.adding;
        minicode_ui::menu::picker::picker_line(
            id,
            Role::MenuItem,
            Icon::new(icon, px(16.), theme.text),
            label,
            false,
            PickerRowState::Idle.disabled(!enabled),
            theme,
        )
        .debug_selector(move || id.to_owned())
        .relative()
        .children(minicode_ui::locator::locator(
            cx,
            if enabled {
                minicode_ui::locator::Target::Press
            } else {
                minicode_ui::locator::Target::Surface
            },
            Some(id.into()),
            label.into(),
        ))
        .when(!enabled, |row| row.opacity(DISABLED).cursor_default())
        .when(enabled, |row| {
            row.reachable(minicode_outline(theme))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |quick, _, window, cx| act(quick, window, cx)))
        })
    }

    pub(super) fn attach_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.picker == Some(Picker::Attachments)).then(|| {
            let dismiss = cx.entity().downgrade();
            minicode_ui::menu::picker::picker_popover(
                "quick-attach-menu",
                Anchor::Slot(self.plus_anchor.clone()),
            )
            .options(PopoverOptions {
                side: Side::Top,
                align: Align::Start,
                gap: px(MENU_GAP),
                viewport_margin: px(MENU_PAD),
                width: Some(px(MENU_WIDTH)),
                ..PopoverOptions::default()
            })
            .on_dismiss(move |_, window, cx| {
                let _gone = dismiss.update(cx, |quick, cx| quick.close_picker(window, cx));
            })
            .child(
                minicode_ui::menu::picker::picker_panel()
                    .child(self.menu_row(
                        "quick-choose-files",
                        HugeIcon::ImagePlus,
                        CHOOSE_FILES,
                        theme,
                        cx,
                        Self::choose_files,
                    ))
                    .child(self.menu_row(
                        "quick-take-screenshot",
                        HugeIcon::Maximize2,
                        TAKE_SCREENSHOT,
                        theme,
                        cx,
                        Self::take_screenshot,
                    )),
            )
            .into_any_element()
        })
    }

    pub(super) fn attachment_chips(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.files.is_empty() {
            return None;
        }
        let this = cx.entity().downgrade();
        let play = self.play_file(cx);
        let open: FileAction = Rc::new(move |file, window, cx| {
            if file.photo.is_none() {
                if file.opens_as_video() {
                    play(file, window, cx);
                }
                return;
            }
            let _gone = this.update(cx, |quick, cx| quick.open_photo(file, window, cx));
        });
        let this = cx.entity().downgrade();
        let remove: FileAction = Rc::new(move |file, _, cx| {
            let _gone = this.update(cx, |quick, cx| quick.remove_file(&file.id, cx));
        });
        let removable = Some(&remove);
        Some(
            div()
                .id("quick-attachments")
                .debug_selector(|| "quick-attachments".to_owned())
                .named(Role::Group, "Attachments")
                .flex()
                .flex_none()
                .flex_wrap()
                .gap(px(CHIPS_GAP))
                .max_h(px(CHIPS_MAX))
                .overflow_y_scroll()
                .px(px(CHIPS_X))
                .pt(px(CHIPS_TOP))
                .pb(px(CHIPS_BOTTOM))
                .children(
                    self.files
                        .iter()
                        .map(|file| composer_files::chip(file, theme, &open, removable, true)),
                )
                .into_any_element(),
        )
    }

    pub(super) fn drop_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (line, fill) = (theme.accent.opacity(DROP_LINE), theme.bg.opacity(DROP_FILL));
        let accepts = self.can_collect();
        div()
            .id("quick-drop")
            .debug_selector(|| "quick-drop".to_owned())
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.xl)
            .border_1()
            .border_dashed()
            .border_color(gpui::transparent_black())
            .opacity(0.)
            .text_step(DROP_TEXT)
            .text_color(theme.accent)
            .when(accepts, |zone| {
                zone.drag_over::<gpui::ExternalPaths>(move |zone, _, _, _| {
                    zone.opacity(1.).border_color(line).bg(fill)
                })
            })
            .on_drop(cx.listener(|quick, paths: &gpui::ExternalPaths, _, cx| {
                quick.drop_paths(paths, cx);
            }))
            .child(DROP_TO_ATTACH)
    }

    pub(super) fn photo_viewer(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let viewing = self.viewing.as_ref()?;
        let closer = cx.entity().downgrade();
        Some(viewer(
            &viewer_look(theme),
            window,
            cx,
            viewing,
            &self.viewer_focus,
            move |window, cx| {
                let _gone = closer.update(cx, |quick, cx| quick.close_photo(window, cx));
            },
        ))
    }
}
