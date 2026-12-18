use super::*;
use crate::activity::Fold;
use std::hash::Hash;

#[derive(Clone, Copy)]
pub(super) enum RowSource {
    User(usize),
    Agent { source: usize, activity: u64 },
}

fn key(item: &Item) -> RowKey {
    match item {
        Item::Reply { id, .. } => RowKey::Reply(id.clone()),
        Item::Receipts(group) => RowKey::Receipts(group.id.clone()),
        Item::Asked { id, .. } => RowKey::Asked(id.clone()),
        Item::Queued { id, .. } | Item::QueuedAutomation { id, .. } => RowKey::Queued(id.clone()),
        Item::QueuedReceipts { group, .. } => RowKey::Queued(group.id.clone()),
        Item::QueuePause(_) => RowKey::QueuePause,
        Item::Reported(_) => RowKey::Reported,
        Item::Tasks(block) | Item::Visual(block) => RowKey::Part(block.id().to_owned()),
        Item::Image { id, .. } => RowKey::Part(id.clone()),
        Item::Batch(batch) => RowKey::Batch(batch.id.clone()),
        Item::Background(row) => RowKey::Background(row.id.clone()),
        Item::Output { id, .. } => RowKey::Output(id.clone()),
        Item::Live { turn, .. } => RowKey::Live(turn.clone()),
        Item::Subagents { turn, .. } => RowKey::Subagents(turn.clone()),
        Item::Alert(turn) => RowKey::Alert(turn.clone()),
        Item::Top => RowKey::Top,
        Item::Brief => RowKey::Brief,
        Item::Skeleton | Item::ReadFailed { .. } => RowKey::Read,
        Item::Archived => RowKey::Archived,
        Item::Operation(key, _) => RowKey::Operation(key),
        Item::Empty => RowKey::Empty,
        Item::Bottom => RowKey::Bottom,
        Item::Block(block, _) => RowKey::Block(block.id().to_owned()),
        Item::Request(shown) => RowKey::Request(request_id(&shown.request).to_owned()),
        Item::Failed(failed) => RowKey::Failed(failed.turn.clone()),
        Item::Limit { turn, .. } => RowKey::Limit(turn.clone()),
        Item::Notice { id, .. } => RowKey::Notice(id.clone()),
        Item::Card(kind) => RowKey::Card(*kind),
        Item::Note(text) => RowKey::Note(text.clone()),
        Item::TurnNote { id, .. } => RowKey::TurnNote(id.clone()),
        Item::Foot(foot) => RowKey::Foot(foot.turn.clone()),
    }
}

fn signature(value: &impl std::fmt::Debug) -> u64 {
    #[cfg(test)]
    gpui::frame_stats::count("row debug signatures");
    let mut hasher = DefaultHasher::new();
    hasher.write(format!("{value:?}").as_bytes());
    hasher.finish()
}

pub(super) fn row(item: &Item, folds: &Folds) -> Row<RowKey> {
    let signature = match item {
        Item::Reply { text, .. } => signature(text),
        Item::Receipts(group) => signature(&(group, folds)),
        Item::Asked { asked, .. } => signature(asked),
        Item::Queued {
            copy,
            files,
            discard,
            ..
        } => signature(&(copy, files, discard)),
        Item::QueuedAutomation {
            automation,
            discard,
            ..
        } => signature(&(automation, discard)),
        Item::QueuedReceipts { group, discard } => signature(&(group, discard, folds)),
        Item::QueuePause(action) => signature(action),
        Item::Reported(block) => signature(block),
        Item::Tasks(block) => signature(block),
        Item::Visual(block) => signature(&(Arc::as_ptr(block) as usize)),
        Item::Image { file, .. } => signature(file),
        Item::Batch(batch) => signature(&(batch, folds)),
        Item::Background(row) => signature(row),
        Item::Output { output, read, .. } => signature(&(output, read)),
        Item::Live { view, steps, .. } => signature(&(view, steps, folds)),
        Item::Subagents { rows, .. } => signature(rows),
        Item::ReadFailed { reason, loaded } => signature(&(reason, loaded)),
        Item::Operation(_, outcome) => signature(outcome),
        Item::Block(block, files) => signature(&(Arc::as_ptr(block) as usize, files)),
        Item::Request(shown) => signature(shown),
        Item::Failed(failed) => signature(failed),
        Item::Limit {
            limit, disabled, ..
        } => signature(&(limit, disabled)),
        Item::Notice { text, .. } => signature(text),
        Item::TurnNote { text, .. } => {
            let mut hasher = DefaultHasher::new();
            hasher.write(text.as_bytes());
            hasher.finish()
        }
        Item::Foot(foot) => {
            let mut hasher = DefaultHasher::new();
            foot.hash(&mut hasher);
            hasher.finish()
        }
        Item::Alert(_)
        | Item::Top
        | Item::Brief
        | Item::Skeleton
        | Item::Archived
        | Item::Empty
        | Item::Bottom
        | Item::Card(_)
        | Item::Note(_) => 0,
    };
    Row {
        key: key(item),
        signature,
    }
}

fn controls(hasher: &mut DefaultHasher, folds: &Folds, fold: Fold, steps: &[ActivityStep]) {
    let open = folds.is_open(&fold);
    open.hash(hasher);
    if open {
        for step in steps {
            folds.is_open(&Fold::Step(step.id.clone())).hash(hasher);
        }
    }
}

fn photo_signature(photo: &Photo, hasher: &mut DefaultHasher) {
    std::mem::discriminant(photo).hash(hasher);
    match photo {
        Photo::Ready(decoded) => {
            decoded.image.id.hash(hasher);
            decoded.width.to_bits().hash(hasher);
            decoded.height.to_bits().hash(hasher);
        }
        Photo::Failed(reason) => reason.hash(hasher),
        Photo::Chip | Photo::Loading => {}
    }
}

pub(super) fn source_row(
    item: &Item,
    folds: &Folds,
    source: Option<RowSource>,
    available: bool,
) -> Row<RowKey> {
    let base = match (item, source) {
        (Item::Block(block, files), Some(_)) if files.is_empty() => {
            Arc::as_ptr(block) as usize as u64
        }
        (Item::Receipts(_) | Item::Asked { .. }, Some(RowSource::User(source))) => source as u64,
        (
            Item::Reply { .. }
            | Item::Tasks(_)
            | Item::Visual(_)
            | Item::Image { .. }
            | Item::Batch(_)
            | Item::Background(_)
            | Item::Live { .. },
            Some(RowSource::Agent { activity, .. }),
        ) => activity,
        (Item::Notice { .. } | Item::TurnNote { .. }, Some(RowSource::Agent { source, .. })) => {
            source as u64
        }
        _ => return row(item, folds),
    };
    let mut hasher = DefaultHasher::new();
    base.hash(&mut hasher);
    match item {
        Item::Image { file, .. } => photo_signature(&file.photo, &mut hasher),
        Item::Batch(batch) => controls(
            &mut hasher,
            folds,
            Fold::Batch(batch.id.clone()),
            &batch.steps,
        ),
        Item::Live { turn, steps, .. } => {
            available.hash(&mut hasher);
            controls(&mut hasher, folds, Fold::Live(turn.clone()), steps);
        }
        Item::Background(_) => available.hash(&mut hasher),
        Item::Receipts(group) => {
            for receipt in &group.receipts {
                folds
                    .is_open(&Fold::Receipt(receipts::body_key(&group.id, receipt)))
                    .hash(&mut hasher);
            }
        }
        Item::Asked { asked, .. } => signature(&(&asked.face, &asked.name)).hash(&mut hasher),
        _ => {}
    }
    Row {
        key: key(item),
        signature: hasher.finish(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_ui::photos::Decoded;

    #[test]
    fn photo_completions_refresh_source_rows_without_formatting_unchanged_file_metadata() {
        let mut file = File {
            file: FileRef {
                key: "image".into(),
                blob_id: Some("image".into()),
                name: "image.png".into(),
                alt: "Image".into(),
                mime_type: "image/png".into(),
                size: 1,
                detail: None,
                from_phone: false,
            },
            photo: Photo::Loading,
        };
        let source = Some(RowSource::Agent {
            source: 1,
            activity: 1,
        });
        let folds = Folds::default();
        gpui::frame_stats::enable();
        gpui::frame_stats::take();
        let stamp = |file: &File| {
            source_row(
                &Item::Image {
                    id: "image".into(),
                    file: file.clone(),
                },
                &folds,
                source,
                true,
            )
        };
        let loading = stamp(&file);
        file.photo = Photo::Ready(Decoded::new(
            Arc::new(gpui::RenderImage::new(Vec::new())),
            1.,
            1.,
        ));
        let ready = stamp(&file);
        assert_ne!(loading.signature, ready.signature);
        assert_eq!(stamp(&file), ready);
        file.photo = Photo::Ready(Decoded::new(
            Arc::new(gpui::RenderImage::new(Vec::new())),
            2.,
            1.,
        ));
        let replaced = stamp(&file);
        assert_ne!(ready.signature, replaced.signature);
        file.photo = Photo::Failed("Synthetic refusal".into());
        assert_ne!(replaced.signature, stamp(&file).signature);
        assert_eq!(
            gpui::frame_stats::take()
                .counters
                .iter()
                .find(|(name, _)| *name == "row debug signatures")
                .map_or(0, |(_, count)| *count),
            0
        );
    }
}
