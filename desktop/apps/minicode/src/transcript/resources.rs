use super::*;
use crate::link_preview::{GithubPreview, ReplyLinks, StatusReads};
use gpui::Entity;
use minicode_connection::minicode_protocol::sessions::Attachment;
use minicode_markdown::Block as MarkdownBlock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFit {
    Thumbnail,
    Preview,
    Full,
}

#[derive(Default)]
pub(super) struct Resources {
    turns: HashMap<String, TurnResources>,
    pub(super) documents: HashMap<String, DocumentResources>,
    replies: Rc<ReplyLinks>,
    reads: StatusReads,
    undiscovered: bool,
}

#[derive(PartialEq, Eq)]
pub(super) struct DocumentResources {
    pub(super) images: HashSet<String>,
    links: Vec<String>,
}

struct TurnResources {
    row: usize,
    user: bool,
    images: Vec<(String, u64)>,
    path_images: Vec<Attachment>,
    links: Vec<String>,
}

impl Resources {
    pub(super) fn sync_turns(&mut self, old: &[Turn], new: &[Turn], changes: &TurnChanges) {
        for turn in old {
            self.turns.remove(turn.id());
        }
        if changes.old.len() != changes.new.len() {
            for resource in self.turns.values_mut() {
                if resource.row >= changes.old.end {
                    resource.row = resource.row - changes.old.end + changes.new.end;
                }
            }
        }
        #[cfg(test)]
        gpui::frame_stats::add("image turns visited", new.len() as u32);
        for (offset, turn) in new.iter().enumerate() {
            let (images, links) = match turn {
                Turn::User(user) => (
                    user.block
                        .attachments
                        .iter()
                        .filter_map(|attachment| {
                            attachments::sent_photo_blob(attachment)
                                .map(|blob| (blob.to_owned(), attachment.size))
                        })
                        .collect::<Vec<_>>(),
                    crate::link_preview::parse_user_message_links(&user.block.text)
                        .into_iter()
                        .map(|(_, link)| link.url)
                        .collect::<Vec<_>>(),
                ),
                Turn::Agent(agent) => (
                    agent
                        .blocks
                        .iter()
                        .filter_map(|block| match block.as_ref() {
                            Block::Image(ImageBlock { image, .. }) => FileRef::of_image(image)
                                .photo_blob()
                                .map(|blob| (blob.to_owned(), image.size)),
                            _ => None,
                        })
                        .collect(),
                    Vec::new(),
                ),
            };
            let path_images: Vec<_> = match turn {
                Turn::User(user) => user
                    .block
                    .attachments
                    .iter()
                    .filter(|file| file.blob_id.is_none() && file.path.is_some())
                    .filter(|file| attachments::sent_photo_key(file).is_some())
                    .cloned()
                    .collect(),
                Turn::Agent(_) => Vec::new(),
            };
            if !images.is_empty() || !path_images.is_empty() || !links.is_empty() {
                self.undiscovered = true;
                self.turns.insert(
                    turn.id().to_owned(),
                    TurnResources {
                        row: changes.new.start + offset,
                        user: matches!(turn, Turn::User(_)),
                        images,
                        path_images,
                        links,
                    },
                );
            }
        }
    }

    pub(super) fn sync_document(&mut self, id: &str, document: &Document) {
        self.apply_document(id, document_resources(document));
    }

    pub(super) fn apply_document(
        &mut self,
        id: &str,
        resources: Option<DocumentResources>,
    ) -> bool {
        match resources {
            Some(resources) => {
                if self.documents.get(id) != Some(&resources) {
                    self.undiscovered = true;
                    self.documents.insert(id.to_owned(), resources);
                }
                true
            }
            None => {
                self.documents.remove(id);
                false
            }
        }
    }

    fn ordered(&self) -> Vec<&TurnResources> {
        let mut turns: Vec<_> = self.turns.values().collect();
        turns.sort_unstable_by_key(|turn| (turn.user, turn.row));
        turns
    }
}

impl Transcript {
    pub(crate) fn take_undiscovered_media(&mut self) -> bool {
        std::mem::take(&mut self.resources.undiscovered)
    }

    pub fn unloaded_path_images(&self) -> Vec<Attachment> {
        self.resources
            .ordered()
            .into_iter()
            .flat_map(|turn| turn.path_images.iter())
            .filter(|file| {
                attachments::sent_photo_key(file).is_some_and(|key| !self.images.contains_key(&key))
            })
            .cloned()
            .collect()
    }

    pub fn unloaded_images(&self) -> Vec<(String, u64)> {
        self.resources
            .ordered()
            .into_iter()
            .flat_map(|turn| turn.images.iter())
            .filter(|(blob, _)| !self.images.contains_key(blob))
            .cloned()
            .collect()
    }

    pub fn unloaded_image_requests(&self) -> Vec<(String, u64, ImageFit)> {
        let mut previews = HashSet::new();
        for turn in self.resources.ordered() {
            if !turn.user {
                for (blob, _) in &turn.images {
                    previews.insert(blob.as_str());
                }
            }
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for turn in self.resources.ordered() {
            for (blob, size) in &turn.images {
                if !self.images.contains_key(blob) && seen.insert(blob.as_str()) {
                    let fit = if turn.user && !previews.contains(blob.as_str()) {
                        ImageFit::Thumbnail
                    } else {
                        ImageFit::Preview
                    };
                    out.push((blob.clone(), *size, fit));
                }
            }
        }
        out
    }

    pub fn unloaded_links(&mut self) -> Vec<String> {
        let mut replies: Vec<_> = self
            .resources
            .documents
            .values()
            .flat_map(|document| document.links.iter())
            .collect();
        replies.sort_unstable();
        let found: Vec<String> = self
            .resources
            .ordered()
            .into_iter()
            .flat_map(|turn| turn.links.iter())
            .chain(replies)
            .cloned()
            .collect();
        let mut urls = Vec::new();
        for url in found {
            if !self.links.contains_key(&url) {
                self.links.insert(url.clone(), None);
                urls.push(url);
            }
        }
        urls
    }

    pub fn status_reads(&self) -> StatusReads {
        self.resources.reads.clone()
    }

    pub fn set_github_link(&mut self, url: String, preview: Entity<GithubPreview>) {
        self.resources.replies.insert(url.clone(), preview.clone());
        self.set_link(
            url,
            LinkMeta {
                github: Some(preview),
                ..Default::default()
            },
        );
    }

    pub(super) fn reply_links(&self) -> Rc<dyn minicode_ui::markdown::LinkReferences> {
        self.resources.replies.clone()
    }
}

pub(super) fn document_resources(document: &Document) -> Option<DocumentResources> {
    let images = inline_images::document_sources(document);
    let links = work_item_links(document);
    (!images.is_empty() || !links.is_empty()).then_some(DocumentResources { images, links })
}

fn work_item_links(document: &Document) -> Vec<String> {
    fn inlines(inlines: &[minicode_markdown::Inline], out: &mut Vec<String>) {
        out.extend(
            minicode_ui::markdown::linked_prose(inlines)
                .iter()
                .filter_map(|inline| inline.link.as_ref())
                .filter(|link| minicode_display::github::parse_github_work_item_url(link).is_some())
                .cloned(),
        );
    }
    fn walk(block: &MarkdownBlock, out: &mut Vec<String>) {
        match block {
            MarkdownBlock::Paragraph(found) | MarkdownBlock::Heading { inlines: found, .. } => {
                inlines(found, out)
            }
            MarkdownBlock::Table { header, rows, .. } => {
                for cell in header.iter().chain(rows.iter().flatten()) {
                    inlines(cell, out);
                }
            }
            MarkdownBlock::List { items, .. } => {
                for block in items.iter().flat_map(|item| item.blocks.iter()) {
                    walk(block, out);
                }
            }
            MarkdownBlock::Quote(blocks) | MarkdownBlock::Footnote { blocks, .. } => {
                for block in blocks {
                    walk(block, out);
                }
            }
            _ => {}
        }
    }
    let mut links = Vec::new();
    for top in document.blocks() {
        walk(&top.block, &mut links);
    }
    links.sort_unstable();
    links.dedup();
    links
}
