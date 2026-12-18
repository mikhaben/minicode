use gpui::{
    App, Context, Entity, EventEmitter, IntoElement, PathPromptOptions, Render, Window, div,
    prelude::*, px,
};
use minicode_app_client::rules::appearance_prefs::{
    self as rules, ChatBackgroundScope, NewThreadBackgroundEffect,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::controls::{Segmented, SegmentedLook, Select, SelectLook, Slider, SliderLook};
use minicode_ui::modal::{Modal, ModalFocus, Motion, Phase, modal};
use minicode_ui::{Button, theme};

use super::{
    ProjectImages,
    assets::{self, Background},
};
use crate::settings::appearance::Preferences;
use crate::settings::background::BackgroundPreview;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

pub struct Close;

pub struct BackgroundDialog {
    project: String,
    name: String,
    controls: Background,
    preview: Entity<BackgroundPreview>,
    focus: ModalFocus,
    busy: bool,
    error: Option<String>,
}

impl EventEmitter<Close> for BackgroundDialog {}

impl BackgroundDialog {
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    pub fn new(project: String, name: String, cx: &mut Context<Self>) -> Self {
        let global = cx.try_global::<Preferences>().cloned().unwrap_or_default();
        let initial = cx
            .try_global::<ProjectImages>()
            .map(|images| images.0.borrow().background(&project, &global))
            .unwrap_or(Ok(None));
        let (controls, error) = match initial {
            Ok(Some(controls)) => (controls, None),
            Ok(None) => (Background::from_global(&global), None),
            Err(error) => (Background::from_global(&global), Some(error)),
        };
        let preview = cx.new(|_| BackgroundPreview::project_preview());
        let mut dialog = Self {
            project,
            name,
            controls,
            preview,
            focus: ModalFocus::new(cx),
            busy: false,
            error,
        };
        dialog.sync_preview(cx);
        dialog
    }

    fn sync_preview(&mut self, cx: &mut Context<Self>) {
        let global = cx.try_global::<Preferences>().cloned().unwrap_or_default();
        let (path, effect) = if self.controls.path.is_empty() {
            (
                global.background_path,
                crate::settings::background::effect(&global.background_effect),
            )
        } else {
            (self.controls.path.clone(), self.controls.effect)
        };
        self.preview.update(cx, |preview, cx| {
            preview.configure(path, effect, true, true, self.controls.empty_opacity, cx)
        });
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.controls.path.is_empty() {
            self.error = cx
                .try_global::<ProjectImages>()
                .map(|images| {
                    images
                        .0
                        .borrow_mut()
                        .change_background(&self.project, self.controls.clone())
                })
                .unwrap_or_else(|| Err("Project image storage is unavailable.".into()))
                .err();
        }
        self.sync_preview(cx);
        cx.refresh_windows();
        cx.notify();
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(images) = cx.try_global::<ProjectImages>().cloned() else {
            self.error = Some("Project image storage is unavailable.".into());
            cx.notify();
            return;
        };
        self.busy = true;
        self.error = None;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose background image".into()),
        });
        let directory = images.0.borrow().backgrounds_dir.clone();
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    let source = paths[0].clone();
                    cx.background_executor()
                        .spawn(
                            async move { assets::import_background(&source, &directory).map(Some) },
                        )
                        .await
                }
                Ok(Ok(_)) => Ok(None),
                _ => Err("Could not open the image picker.".into()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Some(image)) => match images.0.borrow_mut().save_background(
                        &this.project,
                        image,
                        this.controls.clone(),
                    ) {
                        Ok(change) => {
                            this.controls.path = change.path.unwrap_or_default();
                            this.error = change.cleanup_error;
                        }
                        Err(error) => this.error = Some(error),
                    },
                    Ok(None) => {}
                    Err(error) => this.error = Some(error),
                }
                this.sync_preview(cx);
                cx.refresh_windows();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let result = cx
            .try_global::<ProjectImages>()
            .map(|images| images.0.borrow_mut().clear_background(&self.project))
            .unwrap_or_else(|| Err("Project image storage is unavailable.".into()));
        match result {
            Ok(change) => {
                self.error = change.cleanup_error;
                self.controls = Background::from_global(
                    &cx.try_global::<Preferences>().cloned().unwrap_or_default(),
                );
                self.sync_preview(cx);
                cx.refresh_windows();
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }
}

fn effect_label(effect: NewThreadBackgroundEffect) -> &'static str {
    match effect {
        NewThreadBackgroundEffect::None => "None",
        NewThreadBackgroundEffect::Dither => "Dither",
        NewThreadBackgroundEffect::Ascii => "ASCII",
        NewThreadBackgroundEffect::Halftone => "Halftone",
        NewThreadBackgroundEffect::Scanlines => "Scanlines",
        NewThreadBackgroundEffect::GradientBlur => "Haze",
    }
}

fn effect_description(effect: NewThreadBackgroundEffect) -> &'static str {
    match effect {
        NewThreadBackgroundEffect::None => "Shows the original artwork.",
        NewThreadBackgroundEffect::Dither => "Rebuilds the artwork with a dithered color palette.",
        NewThreadBackgroundEffect::Ascii => {
            "Recreates the artwork with colored characters on black."
        }
        NewThreadBackgroundEffect::Halftone => {
            "Recreates the artwork with colored print dots on black."
        }
        NewThreadBackgroundEffect::Scanlines => {
            "Adds a pronounced horizontal display-line texture."
        }
        NewThreadBackgroundEffect::GradientBlur => {
            "Blurs and fades the artwork into the background below."
        }
    }
}

impl Render for BackgroundDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *theme(cx);
        let own = !self.controls.path.is_empty();
        let weak = cx.weak_entity();
        let effect_owner = cx.weak_entity();
        let scope_owner = cx.weak_entity();
        let content = div()
            .id("project-background-panel")
            .debug_selector(|| "project-background-panel".into())
            .flex()
            .flex_col()
            .w(px(420.).min(window.viewport_size().width - px(24.)))
            .max_h(window.viewport_size().height - px(32.))
            .rounded(RADIUS_DESKTOP.xl)
            .border_1()
            .border_color(look.stroke_control)
            .bg(look.bg)
            .text_color(look.text)
            .text_step(PX_13)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(look.stroke_separator)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child("Background Image")
                            .child(
                                minicode_ui::IconButton::new(
                                    "close-project-background",
                                    minicode_ui::icon::HugeIcon::X,
                                    px(14.),
                                    "Close",
                                )
                                .size(minicode_ui::IconButtonSize::Large)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Close))),
                            ),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child(format!("Choose a background image for {}", self.name)),
                    ),
            )
            .child(
                div()
                    .id("project-background-scroll")
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(self.preview.clone())
                    .child(
                        Button::secondary(
                            "choose-project-background",
                            if self.busy {
                                "Saving image…"
                            } else if own {
                                "Change image"
                            } else {
                                "Choose image"
                            },
                        )
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
                    )
                    .child(
                        div()
                            .text_step(PX_11)
                            .text_color(look.text_tertiary)
                            .child(if own {
                                "This image overrides the global background for this project."
                            } else {
                                "This project currently follows the global Appearance setting."
                            }),
                    )
                    .children(
                        self.error.clone().map(|error| {
                            div().text_step(PX_12).text_color(look.failed).child(error)
                        }),
                    )
                    .when(own, |view| {
                        view.child(
                            div()
                                .border_t_1()
                                .border_color(look.stroke_separator)
                                .pt_4()
                                .flex()
                                .justify_between()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .text_step(PX_13)
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .child("Background effect"),
                                        )
                                        .child(
                                            div()
                                                .text_step(PX_11)
                                                .text_color(look.text_tertiary)
                                                .truncate()
                                                .child(effect_description(self.controls.effect)),
                                        ),
                                )
                                .child(
                                    Select::new(
                                        "project-background-effect",
                                        "Project background effect",
                                        rules::NEW_THREAD_BACKGROUND_EFFECTS
                                            .into_iter()
                                            .map(|effect| (effect, effect_label(effect).into()))
                                            .collect(),
                                        self.controls.effect,
                                        SelectLook::minicode(&look),
                                    )
                                    .width(px(144.))
                                    .on_change(
                                        move |effect, _, cx| {
                                            let _ = effect_owner.update(cx, |this, cx| {
                                                this.controls.effect = *effect;
                                                this.save(cx);
                                            });
                                        },
                                    ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child("Show on")
                            .child(
                                Segmented::new(
                                    "project-background-scope",
                                    "Show project background on",
                                    vec![
                                        (ChatBackgroundScope::Empty, "Empty only".into()),
                                        (ChatBackgroundScope::All, "All sessions".into()),
                                    ],
                                    self.controls.scope,
                                    SegmentedLook::minicode(&look),
                                )
                                .on_change(move |scope, _, cx| {
                                    let _ = scope_owner.update(cx, |this, cx| {
                                        this.controls.scope = *scope;
                                        this.save(cx);
                                    });
                                }),
                            ),
                    )
                    .children([true, false].map(|empty| {
                        let owner = cx.weak_entity();
                        let value = if empty {
                            self.controls.empty_opacity
                        } else {
                            self.controls.session_opacity
                        } * 100.;
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(if empty {
                                "Empty chat visibility"
                            } else {
                                "Session visibility"
                            })
                            .child(
                                Slider::new(
                                    if empty {
                                        "project-empty-opacity"
                                    } else {
                                        "project-session-opacity"
                                    },
                                    if empty {
                                        "Project background visibility in empty chats"
                                    } else {
                                        "Project background visibility in sessions"
                                    },
                                    rules::CHAT_BACKGROUND_OPACITY_MIN as f32 * 100.
                                        ..=rules::CHAT_BACKGROUND_OPACITY_MAX as f32 * 100.,
                                    1.,
                                    value,
                                    SliderLook::minicode(&look),
                                )
                                .display(format!("{}%", value.round()))
                                .on_change(move |value, _, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        if empty {
                                            this.controls.empty_opacity = value / 100.;
                                        } else {
                                            this.controls.session_opacity = value / 100.;
                                        }
                                        this.save(cx);
                                    });
                                }),
                            )
                    }))
                    .when(own, |view| {
                        view.child(
                            Button::secondary(
                                "remove-project-background",
                                "Remove background image",
                            )
                            .danger(true)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
                        )
                    }),
            );
        let content = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(content);
        modal(
            window,
            cx,
            Modal {
                id: "project-background-dialog".into(),
                scrim: look.scrim,
                ease: minicode_theme::MOTION.ease,
                blur: None,
                motion: Motion::Lift,
                phase: Phase::Entering,
                opening: 0,
            },
            &self.focus,
            content,
            move |_, cx| {
                let _ = weak.update(cx, |_, cx| cx.emit(Close));
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn the_background_modal_lift_settles_and_restarts(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated background settings");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let dialog = cx.new(|cx| BackgroundDialog::new("/project".into(), "Project".into(), cx));
        crate::objective_editor::tests::assert_owner_lift(
            dialog,
            "project-background-panel",
            1.,
            cx,
        );
    }

    #[gpui::test]
    fn project_scope_click_is_persisted_without_changing_global_or_another_project(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated project background");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let images = cx.read(|cx| cx.global::<ProjectImages>().clone());
        let source = root.path().join("source.png");
        image::RgbaImage::new(2, 2)
            .save(&source)
            .expect("synthetic pixels");
        let mut controls = Background::from_global(&Preferences::default());
        controls.empty_opacity = 0.4;
        let imported =
            assets::import_background(&source, &images.0.borrow().backgrounds_dir).expect("import");
        let change = images
            .0
            .borrow_mut()
            .save_background("/project", imported, controls)
            .expect("save");
        assert!(change.cleanup_error.is_none());
        let (dialog, cx) = cx.add_window_view(|_, cx| {
            BackgroundDialog::new("/project".into(), "Project".into(), cx)
        });
        cx.run_until_parked();
        let scope = cx
            .debug_bounds("project-background-scope-option-0")
            .expect("empty-only radio");
        cx.simulate_click(scope.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            images
                .0
                .borrow()
                .background("/project", &Preferences::default())
                .expect("project setting")
                .expect("override")
                .scope,
            ChatBackgroundScope::Empty
        );
        assert!(
            images
                .0
                .borrow()
                .background("/other", &Preferences::default())
                .expect("other project")
                .is_none()
        );
        assert_eq!(
            cx.read(|cx| cx.global::<Preferences>().background_scope.clone()),
            "all"
        );
        dialog.update(cx, |dialog, cx| dialog.remove(cx));
        assert!(
            images
                .0
                .borrow()
                .background("/project", &Preferences::default())
                .expect("cleared project")
                .is_none()
        );
        assert!(!std::path::Path::new(&change.path.expect("owned image")).exists());
        assert!(source.is_file());
    }
}
