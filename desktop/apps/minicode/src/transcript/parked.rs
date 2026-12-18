use super::*;
use minicode_app_client::rules::blobs::Blob;
use minicode_ui::photos::Decoded;

#[derive(Clone)]
pub(crate) struct ReplySource(Arc<Block>);

impl ReplySource {
    pub(super) fn of(reply: &Arc<Block>) -> Self {
        debug_assert!(matches!(reply.as_ref(), Block::Assistant(_)));
        Self(reply.clone())
    }

    pub(crate) fn text(&self) -> &str {
        match self.0.as_ref() {
            Block::Assistant(reply) => &reply.text,
            _ => "",
        }
    }
}

#[derive(Default)]
pub(super) struct Parked {
    pub(super) active: bool,
    images: HashSet<String>,
}

impl Transcript {
    pub(crate) fn is_parked(&self) -> bool {
        self.parked.active
    }

    pub(crate) fn park(&mut self) -> Vec<Arc<gpui::RenderImage>> {
        self.parked.active = true;
        if let Some(turns) = &self.turns {
            let turns = turns.list().clone();
            self.park_documents(&turns);
        }
        let mut released = Vec::new();
        for (key, load) in &mut self.images {
            if let ImageLoad::Ready(decoded) = load
                && let Some(full) = decoded.park()
            {
                self.parked.images.insert(key.clone());
                released.push(full);
            }
        }
        released
    }

    pub(super) fn park_documents(&mut self, turns: &[Turn]) {
        self.on_demand_documents.get_mut().clear();
        for turn in turns {
            let Turn::Agent(agent) = turn else {
                continue;
            };
            if self.running_turns.contains(&agent.id) {
                continue;
            }
            for block in &agent.blocks {
                if matches!(block.as_ref(), Block::Assistant(_))
                    && self.documents.remove(block.id()).is_some()
                {
                    self.pending_documents
                        .insert(block.id().to_owned(), ReplySource::of(block));
                }
            }
        }
        self.documents.shrink_to_fit();
    }

    pub(crate) fn unpark(&mut self) -> Vec<(String, Arc<Blob>)> {
        self.parked.active = false;
        let replies = self
            .turns
            .iter()
            .flat_map(|turns| turns.list().iter().rev());
        self.pending_queue = replies
            .filter_map(|turn| match turn {
                Turn::Agent(agent) => Some(agent.blocks.iter().rev()),
                Turn::User(_) => None,
            })
            .flatten()
            .map(|block| block.id())
            .filter(|id| self.pending_documents.contains_key(*id))
            .map(str::to_owned)
            .collect();
        self.parked
            .images
            .iter()
            .filter_map(|key| match self.images.get(key)? {
                ImageLoad::Ready(decoded) => Some((key.clone(), decoded.encoded_source()?.clone())),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn restore_image(
        &mut self,
        key: &str,
        source: &Arc<Blob>,
        full: Decoded,
    ) -> Option<Decoded> {
        if self.parked.active {
            return None;
        }
        let Some(ImageLoad::Ready(shown)) = self.images.get_mut(key) else {
            return None;
        };
        if !shown
            .encoded_source()
            .is_some_and(|held| Arc::ptr_eq(held, source))
            || !self.parked.images.remove(key)
        {
            return None;
        }
        Some(std::mem::replace(shown, full))
    }

    pub fn set_image(&mut self, blob_id: String, mut load: ImageLoad) -> Option<ImageLoad> {
        self.parked.images.remove(&blob_id);
        if self.parked.active
            && let ImageLoad::Ready(decoded) = &mut load
            && decoded.park().is_some()
        {
            self.parked.images.insert(blob_id.clone());
        }
        self.images.insert(blob_id, load)
    }

    #[cfg(test)]
    pub(crate) fn image_bytes(&self) -> usize {
        self.images
            .values()
            .filter_map(|load| match load {
                ImageLoad::Ready(decoded) => Some(decoded.bytes()),
                _ => None,
            })
            .sum()
    }

    #[cfg(test)]
    pub(crate) fn parsed_replies(&self) -> usize {
        self.documents.len() + self.on_demand_documents.borrow().len()
    }
}
