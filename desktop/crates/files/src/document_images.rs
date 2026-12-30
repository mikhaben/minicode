use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{App, AppContext, Context, Entity, IntoElement, Subscription};
use minicode_app_client::rules::blobs::Blob;
use minicode_app_client::rules::file_bytes::read_file_bytes;
use minicode_app_client::rules::file_preview::{resolve_document_image, sniff_document_image_mime};
use minicode_connection::minicode_protocol::workspace::{FilesReadBytes, ReadPurpose};
use minicode_markdown::{Block, Inline, TopBlock};
use minicode_ui::markdown::images::{DocumentImage, ImageElement, ImageLoader};
use minicode_ui::markdown::{ImageContent, MarkdownLook};
use minicode_ui::photos::{ImageLoad, decoded_image};

use super::DocumentPreview;
use minicode_app_core::machine::Machine;

#[cfg(test)]
#[path = "document_images_tests.rs"]
mod tests;

pub(super) struct DocumentImages {
    machine: Machine,
    path: String,
    root: String,
    loaded: HashMap<String, (Entity<DocumentImage>, Subscription)>,
}

fn image_inlines<'a>(block: &'a Block, out: &mut Vec<&'a Inline>) {
    match block {
        Block::Paragraph(inlines) | Block::Heading { inlines, .. } => {
            out.extend(inlines.iter().filter(|inline| inline.image.is_some()))
        }
        Block::List { items, .. } => {
            for item in items {
                for block in &item.blocks {
                    image_inlines(block, out);
                }
            }
        }
        Block::Quote(blocks) | Block::Footnote { blocks, .. } => {
            for block in blocks {
                image_inlines(block, out);
            }
        }
        Block::Table { header, rows, .. } => {
            for cell in header.iter().chain(rows.iter().flatten()) {
                out.extend(cell.iter().filter(|inline| inline.image.is_some()));
            }
        }
        _ => {}
    }
}

impl DocumentImages {
    fn sync(&mut self, blocks: &[std::sync::Arc<TopBlock>], cx: &mut Context<DocumentPreview>) {
        let mut inlines = Vec::new();
        for block in blocks {
            image_inlines(&block.block, &mut inlines);
        }
        let sources = inlines
            .into_iter()
            .filter_map(|inline| inline.image.as_ref().map(|image| image.source.clone()))
            .collect::<HashSet<_>>();
        self.loaded.retain(|source, _| sources.contains(source));
        for source in sources {
            if self.loaded.contains_key(&source) {
                continue;
            }
            let loader: Option<ImageLoader> =
                resolve_document_image(&source, &self.path, &self.root).map(|path| {
                    let root = self.root.clone();
                    let machine = self.machine.clone();
                    Rc::new(move |cx: &mut gpui::App| {
                        let (path, root, machine) = (path.clone(), root.clone(), machine.clone());
                        cx.spawn(async move |cx| {
                            let bytes =
                                read_file_bytes(
                                    &path,
                                    ReadPurpose::Preview,
                                    Some(&root),
                                    |params| {
                                        Some(cx.update(|cx| {
                                            machine.request::<FilesReadBytes>(params, cx)
                                        }))
                                    },
                                )
                                .await
                                .ok_or_else(|| {
                                    "The document closed while reading its image".to_owned()
                                })??;
                            let mime = sniff_document_image_mime(&path, &bytes)
                                .ok_or_else(|| format!("{path} is not an image"))?;
                            let svg = cx.update(|cx| cx.svg_renderer());
                            let blob = Blob {
                                name: path,
                                mime_type: mime.into(),
                                size: bytes.len() as u64,
                                bytes,
                            };
                            cx.background_spawn(async move { decoded_image(blob, svg) })
                                .await
                        })
                    }) as ImageLoader
                });
            let image = cx.new(|cx| DocumentImage::new(loader, cx));
            let observe = cx.observe(&image, |preview, _, cx| {
                preview.recount(cx);
                cx.notify();
            });
            self.loaded.insert(source, (image, observe));
        }
    }

    pub(super) fn root(&self) -> &str {
        &self.root
    }
}

impl DocumentPreview {
    pub fn configure_images(
        &mut self,
        machine: Machine,
        path: String,
        root: String,
        cx: &mut Context<Self>,
    ) {
        let mut images = DocumentImages {
            machine,
            path,
            root,
            loaded: HashMap::new(),
        };
        images.sync(self.blocks(), cx);
        self.images = Some(images);
        self.recount(cx);
    }

    pub(super) fn sync_images(&mut self, cx: &mut Context<Self>) {
        if let (Some(images), super::Content::Markdown { blocks, .. }) =
            (&mut self.images, &self.content)
        {
            images.sync(blocks, cx);
        }
    }

    pub(super) fn image_renderer(
        &self,
        look: &MarkdownLook,
        cx: &App,
    ) -> impl Fn(&Inline, gpui::Pixels) -> ImageContent + 'static {
        let loaded = self
            .images
            .as_ref()
            .map(|images| {
                images
                    .loaded
                    .iter()
                    .map(|(source, (image, _))| {
                        (
                            source.clone(),
                            (
                                image.clone(),
                                matches!(image.read(cx).state(), Some(ImageLoad::Failed(_))),
                            ),
                        )
                    })
                    .collect::<HashMap<_, _>>()
            })
            .unwrap_or_default();
        let (size, ink) = (look.text_size, look.quote.ink);
        let paths = self
            .images
            .as_ref()
            .map(|images| (images.path.clone(), images.root.clone()));
        move |inline, font_size| match inline
            .image
            .as_ref()
            .and_then(|spec| loaded.get(&spec.source).map(|resource| (spec, resource)))
        {
            Some((spec, (resource, false))) => ImageContent::Element(
                ImageElement::new(
                    resource.clone(),
                    spec.clone(),
                    inline.text.clone(),
                    size,
                    ink,
                    font_size,
                )
                .into_any_element(),
            ),
            _ => ImageContent::Alt {
                title: inline.image.as_ref().and_then(|spec| {
                    spec.title.clone().or_else(|| {
                        paths.as_ref().and_then(|(path, root)| {
                            resolve_document_image(&spec.source, path, root)
                        })
                    })
                }),
            },
        }
    }

    pub(super) fn image_alt_visible(&self, inline: &Inline, cx: &App) -> bool {
        inline
            .image
            .as_ref()
            .and_then(|spec| self.images.as_ref()?.loaded.get(&spec.source))
            .is_none_or(|(image, _)| matches!(image.read(cx).state(), Some(ImageLoad::Failed(_))))
    }
}
