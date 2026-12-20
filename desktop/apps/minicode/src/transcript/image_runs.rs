use std::ops::Range;

use super::simple::FeedPick;
use super::*;
use minicode_connection::minicode_protocol::sessions::ImageRef;

pub(super) fn generated(item: &TurnItem) -> Option<&ImageRef> {
    match item {
        TurnItem::Block(block) => match block.as_ref() {
            Block::Image(ImageBlock { image, .. }) => Some(image),
            _ => None,
        },
        TurnItem::Activity(_) | TurnItem::Subagents(_) => None,
    }
}

#[derive(Clone, Default)]
pub(super) struct ImageRuns(Vec<Range<usize>>);

impl ImageRuns {
    pub(super) fn of(items: &[TurnItem], shows: impl Fn(usize, &TurnItem) -> bool) -> ImageRuns {
        let mut runs: Vec<Range<usize>> = Vec::new();
        let mut open: Option<Range<usize>> = None;
        for (at, item) in items.iter().enumerate() {
            if !shows(at, item) {
                continue;
            }
            match (generated(item), open.as_mut()) {
                (Some(_), Some(run)) => run.end = at + 1,
                (Some(_), None) => open = Some(at..at + 1),
                (None, _) => runs.extend(open.take().filter(|run| run.len() > 1)),
            }
        }
        runs.extend(open.filter(|run| run.len() > 1));
        ImageRuns(runs)
    }

    pub(super) fn drawn(pick: Option<&FeedPick>, items: &[TurnItem]) -> ImageRuns {
        match pick {
            Some(pick) => pick.images().clone(),
            None => ImageRuns::of(items, |_, _| true),
        }
    }

    pub(super) fn folds(&self, at: usize, item: &TurnItem) -> bool {
        generated(item).is_some() && self.0.iter().any(|run| run.start < at && at < run.end)
    }

    pub(super) fn images<'a>(&self, at: usize, items: &'a [TurnItem]) -> Vec<&'a ImageRef> {
        let run = self
            .0
            .iter()
            .find(|run| run.start == at)
            .cloned()
            .unwrap_or(at..at + 1);
        items[run].iter().filter_map(generated).collect()
    }
}
