use std::rc::Rc;

use gpui::{
    App, Context, Entity, Hsla, IntoElement, ParentElement, RenderOnce, Role, SharedString, Styled,
    Subscription, Task, Window, canvas, div, prelude::*, px, size,
};
use minicode_markdown::InlineImage;

use crate::a11y::Named;
use crate::photos::{Decoded, ImageLoad};
use crate::tooltip::tooltip;
use crate::type_scale::{TextStep, TypeScaled};

mod dimensions;
mod layout;
use layout::sized;

pub const NEAR_IMAGE_MARGIN: f32 = 400.;
pub type ImageLoader = Rc<dyn Fn(&mut App) -> Task<Result<Decoded, String>>>;

pub struct DocumentImage {
    state: Option<ImageLoad>,
    loader: Option<ImageLoader>,
    _loading: Option<Task<()>>,
    _release: Subscription,
}

impl DocumentImage {
    pub fn new(loader: Option<ImageLoader>, cx: &mut Context<Self>) -> Self {
        Self {
            state: loader
                .is_none()
                .then(|| ImageLoad::Failed("Not a project image".into())),
            loader,
            _loading: None,
            _release: cx.on_release(|image, cx| {
                if let Some(ImageLoad::Ready(image)) = image.state.take() {
                    image.release_from_atlas(cx);
                }
            }),
        }
    }

    pub fn state(&self) -> Option<&ImageLoad> {
        self.state.as_ref()
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.state.is_some() {
            return;
        }
        let Some(loader) = self.loader.take() else {
            return;
        };
        self.state = Some(ImageLoad::Loading);
        let read = loader(cx);
        self._loading = Some(cx.spawn(async move |image, cx| {
            let result = read.await;
            let _ = image.update(cx, |image, cx| {
                image.state = Some(match result {
                    Ok(image) => ImageLoad::Ready(image),
                    Err(error) => ImageLoad::Failed(error),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
fn length(value: &str) -> Option<dimensions::Dimension> {
    dimensions::Dimension::parse(value)
}

#[derive(IntoElement)]
pub struct ImageElement {
    resource: Entity<DocumentImage>,
    spec: InlineImage,
    alt: String,
    text_size: TextStep,
    ink: Hsla,
    font_size: gpui::Pixels,
}

impl ImageElement {
    pub fn new(
        resource: Entity<DocumentImage>,
        spec: InlineImage,
        alt: String,
        text_size: TextStep,
        ink: Hsla,
        font_size: gpui::Pixels,
    ) -> Self {
        Self {
            resource,
            spec,
            alt,
            text_size,
            ink,
            font_size,
        }
    }
}

impl RenderOnce for ImageElement {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let id: SharedString = format!("document-image-{}", self.resource.entity_id()).into();
        let base = div()
            .id(id)
            .max_w_full()
            .when(!self.alt.is_empty(), |element| {
                element.named(Role::Image, self.alt.clone())
            })
            .when_some(self.spec.title.clone(), |element, title| {
                element.tooltip(tooltip(title))
            });
        match self.resource.read(cx).state() {
            Some(ImageLoad::Ready(image)) => base
                .debug_selector(|| "document-image-ready".into())
                .child(sized(
                    crate::photos::decoded_img(image.image.clone())
                        .size_full()
                        .object_fit(gpui::ObjectFit::Fill),
                    size(px(image.width), px(image.height)),
                    &self.spec,
                    self.font_size,
                )),
            Some(ImageLoad::Failed(_)) => base
                .when(self.spec.title.is_none(), |element| {
                    element.tooltip(tooltip(self.spec.source.clone()))
                })
                .debug_selector(|| "document-image-failed".into())
                .text_step(self.text_size.em(0.92))
                .italic()
                .text_color(self.ink)
                .child(self.alt),
            _ => {
                let image = self.resource.downgrade();
                base.debug_selector(|| "document-image-loading".into())
                    .child(sized(
                        canvas(
                            move |bounds, window, cx| {
                                let clip = window.content_mask().bounds;
                                if bounds.top() <= clip.bottom() + px(NEAR_IMAGE_MARGIN)
                                    && bounds.bottom() >= clip.top() - px(NEAR_IMAGE_MARGIN)
                                {
                                    let image = image.clone();
                                    cx.defer(move |cx| {
                                        let _ = image.update(cx, |image, cx| image.start(cx));
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .size_full(),
                        size(px(0.), px(0.)),
                        &self.spec,
                        self.font_size,
                    ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn css_image_sizes_keep_the_browser_units_instead_of_using_the_natural_size() {
        for value in [
            "2rem",
            "3em",
            "1in",
            "50vw",
            "calc(100% - 20px)",
            "min(40px, 5em)",
            "auto",
        ] {
            assert!(
                super::length(value).is_some(),
                "valid CSS image dimension {value}"
            );
        }
    }
}
