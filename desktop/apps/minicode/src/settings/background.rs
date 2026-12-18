use std::path::Path;
use std::sync::Arc;

use gpui::{
    App, Context, Entity, IntoElement, ObjectFit, Render, RenderImage, Subscription, Task, Window,
    canvas, div, prelude::*, px,
};
use image::RgbaImage;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::theme;

use super::background_pixels::{Effect, read_image, render_background_scaled};
use minicode_ui::type_scale::{PX_12, TypeScaled};

#[derive(Clone, Debug, PartialEq)]
struct Key {
    path: String,
    effect: Effect,
    width: u32,
    height: u32,
    scale: f32,
    preview: bool,
    empty: bool,
    background: [u8; 3],
}

pub struct BackgroundPreview {
    path: String,
    effect: Effect,
    source: Option<Arc<RgbaImage>>,
    key: Option<Key>,
    image: Option<Arc<RenderImage>>,
    job: Option<Task<()>>,
    pub error: Option<String>,
    preview: bool,
    empty: bool,
    strength: f32,
    height: f32,
    radius: gpui::Pixels,
    empty_label: Option<&'static str>,
    _release: Option<Subscription>,
}

impl BackgroundPreview {
    pub fn new() -> Self {
        Self {
            path: String::new(),
            effect: Effect::None,
            source: None,
            key: None,
            image: None,
            job: None,
            error: None,
            preview: true,
            empty: true,
            strength: 1.,
            height: 144.,
            radius: RADIUS_DESKTOP.md,
            empty_label: None,
            _release: None,
        }
    }

    fn ensure_release(&mut self, cx: &mut Context<Self>) {
        if self._release.is_none() {
            self._release = Some(cx.on_release(|preview, cx| {
                if let Some(image) = preview.image.take() {
                    minicode_ui::photos::release_unused_image(image, cx);
                }
            }));
        }
    }

    pub fn project_preview() -> Self {
        Self {
            height: 160.,
            radius: RADIUS_DESKTOP.lg,
            empty_label: Some("No background selected"),
            ..Self::new()
        }
    }

    pub fn set(&mut self, path: String, effect: Effect, cx: &mut Context<Self>) {
        self.ensure_release(cx);
        if self.path == path && self.effect == effect {
            return;
        }
        if self.path != path {
            self.source = None;
        }
        self.path = path;
        self.effect = effect;
        self.key = None;
        if let Some(image) = self.image.take() {
            minicode_ui::photos::release_unused_image(image, cx);
        }
        self.job = None;
        self.error = None;
        cx.notify();
    }

    pub fn configure(
        &mut self,
        path: String,
        effect: Effect,
        preview: bool,
        empty: bool,
        strength: f32,
        cx: &mut Context<Self>,
    ) {
        if self.empty != empty || self.preview != preview {
            self.key = None;
        }
        self.preview = preview;
        self.empty = empty;
        self.strength = strength;
        self.set(path, effect, cx);
        cx.notify();
    }

    fn prepare(&mut self, width: u32, height: u32, scale: f32, cx: &mut Context<Self>) {
        self.ensure_release(cx);
        let background = theme(cx).bg.to_rgb();
        let key = Key {
            path: self.path.clone(),
            effect: self.effect,
            width,
            height,
            scale,
            preview: self.preview,
            empty: self.empty,
            background: [background.r, background.g, background.b]
                .map(|channel| (channel * 255.).round() as u8),
        };
        if self.path.is_empty() || self.key.as_ref() == Some(&key) {
            return;
        }
        self.key = Some(key.clone());
        let source = self.source.clone();
        let work_key = key.clone();
        let work = cx.background_spawn(async move {
            let source = match source {
                Some(source) => source,
                None => Arc::new(read_image(Path::new(&work_key.path))?),
            };
            let preview = render_background_scaled(
                &source,
                work_key.effect,
                (work_key.width, work_key.height),
                work_key.empty,
                work_key.preview,
                work_key.scale,
                work_key.background,
            );
            let image = minicode_ui::photos::rgba_to_render_image(preview);
            Ok::<_, String>((source, image))
        });
        self.job = Some(cx.spawn(async move |preview, cx| {
            let result = work.await;
            let _ = preview.update(cx, |preview, cx| {
                if preview.key.as_ref() != Some(&key) {
                    if let Ok((_, image)) = result {
                        minicode_ui::photos::release_unused_image(image, cx);
                    }
                    return;
                }
                match result {
                    Ok((source, image)) => {
                        preview.source = Some(source);
                        if let Some(previous) = preview.image.replace(image) {
                            minicode_ui::photos::release_unused_image(previous, cx);
                        }
                        preview.error = None;
                    }
                    Err(error) => {
                        if let Some(previous) = preview.image.take() {
                            minicode_ui::photos::release_unused_image(previous, cx);
                        }
                        preview.error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
    }
}

impl Default for BackgroundPreview {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for BackgroundPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        let scale = window.scale_factor();
        let look = *theme(cx);
        div()
            .relative()
            .w_full()
            .when(self.preview, |view| {
                view.h(px(self.height))
                    .flex_none()
                    .rounded(self.radius)
                    .border_1()
                    .border_color(look.stroke_control)
                    .bg(look.bg)
            })
            .when(!self.preview, |view| view.absolute().inset_0().size_full())
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, _, cx| {
                        let width = (f32::from(bounds.size.width) * scale).round().max(1.) as u32;
                        let height = (f32::from(bounds.size.height) * scale).round().max(1.) as u32;
                        let weak = weak.clone();
                        cx.defer(move |cx: &mut App| {
                            let _ = weak.update(cx, |preview, cx| {
                                preview.prepare(width, height, scale, cx)
                            });
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(self.image.clone().map(|image| {
                minicode_ui::photos::decoded_img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .opacity(self.strength)
            }))
            .when(self.path.is_empty(), |view| {
                view.children(self.empty_label.map(|label| {
                    div()
                        .id("background-empty-preview")
                        .named(gpui::Role::Status, label)
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_step(PX_12)
                        .text_color(look.text_faint)
                        .child(label)
                }))
            })
            .children(self.error.clone().map(|error| {
                div()
                    .absolute()
                    .inset_0()
                    .p_3()
                    .text_step(PX_12)
                    .text_color(look.failed)
                    .child(error)
            }))
    }
}

pub fn effect(value: &str) -> Effect {
    minicode_app_client::rules::appearance_prefs::parse_new_thread_background_effect(Some(value))
}

pub fn layer(empty: bool, window: &mut Window, cx: &mut App) -> Option<Entity<BackgroundPreview>> {
    project_layer(None, empty, window, cx)
}

pub fn project_layer(
    project: Option<&str>,
    empty: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<BackgroundPreview>> {
    let prefs = cx.try_global::<super::appearance::Preferences>()?;
    let mut background = crate::project_appearance::assets::Background {
        path: prefs.background_path.clone(),
        empty_opacity: prefs.empty_opacity,
        session_opacity: prefs.session_opacity,
        scope: minicode_app_client::rules::appearance_prefs::parse_chat_background_scope(Some(
            &prefs.background_scope,
        )),
        effect: effect(&prefs.background_effect),
    };
    let mut error = None;
    if let Some(project) = project
        && let Some(images) = cx.try_global::<crate::project_appearance::ProjectImages>()
    {
        match images.0.borrow().background(project, prefs) {
            Ok(Some(project_background)) => background = project_background,
            Ok(None) => {}
            Err(problem) => error = Some(problem),
        }
    }
    if error.is_none() && (background.path.is_empty() || background.opacity(empty) == 0.) {
        return None;
    }
    let effect = background.effect;
    let strength = background.opacity(empty);
    let layer = window.use_keyed_state("chat-background-layer", cx, |_, _| {
        let mut view = BackgroundPreview::new();
        view.preview = false;
        view
    });
    let current = layer.read(cx);
    if current.path != background.path
        || current.effect != effect
        || current.empty != empty
        || current.strength != strength
        || (error.is_some() && current.error != error)
    {
        let weak = layer.downgrade();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |view, cx| {
                if view.empty != empty {
                    view.key = None;
                }
                view.empty = empty;
                view.strength = strength;
                view.set(background.path, effect, cx);
                if error.is_some() {
                    view.error = error;
                }
                cx.notify();
            });
        });
    }
    Some(layer)
}

pub fn sync(preview: &Entity<BackgroundPreview>, path: String, effect: &str, cx: &mut App) {
    let effect = self::effect(effect);
    preview.update(cx, |preview, cx| preview.set(path, effect, cx));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::flow_tests::until;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn the_empty_project_preview_names_its_visible_state(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let (_, cx) = cx.add_window_view(|_, _| BackgroundPreview::project_preview());
        cx.simulate_a11y_activation();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let controls = cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("background preview tree")
                .controls()
        });
        assert!(
            controls.contains(&minicode_ui::a11y::Control::new(
                "Status",
                "No background selected"
            )),
            "{controls:?}"
        );
    }

    #[gpui::test]
    fn background_revisions_reuse_only_the_current_decoded_source_and_surface_read_failures(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let root = tempfile::tempdir().expect("synthetic backgrounds");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let first = root.path().join("first.png");
        let second = root.path().join("second.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([100, 150, 200, 255]))
            .save(&first)
            .expect("first revision");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 100, 150, 255]))
            .save(&second)
            .expect("second revision");
        let preview = cx.new(|_| BackgroundPreview::new());
        preview.update(cx, |view, cx| {
            view.set(first.to_string_lossy().into_owned(), Effect::None, cx);
            view.prepare(8, 8, 1., cx);
        });
        until(cx, "first image decoded", |cx| {
            preview.read(cx).image.is_some()
        });
        let source = preview.read_with(cx, |view, _| view.source.clone().expect("decoded source"));
        preview.update(cx, |view, cx| {
            view.set(first.to_string_lossy().into_owned(), Effect::Dither, cx);
            assert!(Arc::ptr_eq(
                view.source.as_ref().expect("same revision"),
                &source
            ));
            view.prepare(8, 8, 1., cx);
            view.set(second.to_string_lossy().into_owned(), Effect::None, cx);
            assert!(view.source.is_none());
            assert!(view.image.is_none());
            view.prepare(8, 8, 1., cx);
        });
        until(cx, "new revision replaces pending effect", |cx| {
            preview.read(cx).image.is_some()
        });
        assert_eq!(
            preview.read_with(cx, |view, _| view
                .source
                .as_ref()
                .expect("new source")
                .dimensions()),
            (8, 8)
        );
        preview.update(cx, |view, cx| {
            view.set(
                root.path()
                    .join("missing.png")
                    .to_string_lossy()
                    .into_owned(),
                Effect::None,
                cx,
            );
            view.prepare(8, 8, 1., cx);
        });
        until(cx, "failed read is visible", |cx| {
            preview.read(cx).error.is_some()
        });
        assert!(preview.read_with(cx, |view, _| view.source.is_none() && view.image.is_none()));
        preview.update(cx, |view, cx| {
            view.set(first.to_string_lossy().into_owned(), Effect::None, cx);
            view.prepare(8, 8, 1., cx);
        });
        until(cx, "choosing a new revision recovers", |cx| {
            preview.read(cx).image.is_some()
        });
        assert!(preview.read_with(cx, |view, _| view.error.is_none()));
    }
}
