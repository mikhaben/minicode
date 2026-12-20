use super::*;
use minicode_markdown::Block as MarkdownBlock;
use minicode_ui::markdown::ImageContent;
use minicode_ui::photos::{decoded_img, embedded_image, sized_img};
use minicode_ui::viewer::{Gallery, ViewerItem};

fn note_blob(source: &str) -> Option<&str> {
    let id = source.strip_prefix("blob:")?;
    let parsed = uuid::Uuid::parse_str(id).ok()?;
    (parsed.to_string() == id).then_some(id)
}

fn sources(block: &MarkdownBlock, out: &mut HashSet<String>) {
    match block {
        MarkdownBlock::Paragraph(inlines) | MarkdownBlock::Heading { inlines, .. } => {
            out.extend(
                inlines
                    .iter()
                    .filter_map(|inline| inline.image.as_ref())
                    .filter_map(|image| note_blob(&image.source).map(str::to_owned)),
            );
        }
        MarkdownBlock::List { items, .. } => {
            for item in items {
                for block in &item.blocks {
                    sources(block, out);
                }
            }
        }
        MarkdownBlock::Quote(blocks) | MarkdownBlock::Footnote { blocks, .. } => {
            for block in blocks {
                sources(block, out);
            }
        }
        MarkdownBlock::Table { header, rows, .. } => {
            for cell in header.iter().chain(rows.iter().flatten()) {
                out.extend(
                    cell.iter()
                        .filter_map(|inline| inline.image.as_ref())
                        .filter_map(|image| note_blob(&image.source).map(str::to_owned)),
                );
            }
        }
        _ => {}
    }
}

impl Transcript {
    pub fn unloaded_note_images(&self) -> Vec<String> {
        let found: HashSet<_> = self
            .resources
            .documents
            .values()
            .flat_map(|document| document.images.iter())
            .cloned()
            .collect();
        found
            .into_iter()
            .filter(|id| !self.images.contains_key(id))
            .collect()
    }

    pub fn image_renderer(&self, open: OpenPhoto) -> InlineImageAction {
        let images = self.images.clone();
        Rc::new(move |inline, _| {
            let Some(spec) = &inline.image else {
                return ImageContent::Alt { title: None };
            };
            let image = if spec.source.starts_with("data:image/") {
                Some((
                    embedded_image(spec.source.clone().into()).into_any_element(),
                    None,
                ))
            } else {
                note_blob(&spec.source).and_then(|id| match images.get(id) {
                    Some(ImageLoad::Ready(image)) => {
                        let drawn = if image.is_thumbnail_only() {
                            sized_img(image)
                        } else {
                            decoded_img(image.image.clone())
                        };
                        let shown = ViewerItem::image(image.clone(), inline.text.clone());
                        Some((
                            drawn.max_w_full().into_any_element(),
                            Gallery::new(Rc::from([shown]), 0),
                        ))
                    }
                    _ => None,
                })
            };
            match image {
                Some((image, gallery)) => ImageContent::Element(
                    div()
                        .id(SharedString::from(spec.source.clone()))
                        .debug_selector(|| "reply-inline-image".into())
                        .named(Role::Image, inline.text.clone())
                        .max_w_full()
                        .when_some(gallery, |image, gallery| {
                            let open = open.clone();
                            image
                                .cursor_pointer()
                                .on_click(move |_, window, cx| open(gallery.clone(), window, cx))
                        })
                        .child(image)
                        .into_any_element(),
                ),
                None => ImageContent::Alt {
                    title: spec.title.clone(),
                },
            }
        })
    }
}

pub(super) fn document_sources(document: &Document) -> HashSet<String> {
    let mut found = HashSet::new();
    for block in document.blocks() {
        sources(&block.block, &mut found);
    }
    found
}
