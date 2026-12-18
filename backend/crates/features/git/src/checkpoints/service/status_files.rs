use super::*;

pub(super) fn review_changed() -> CheckpointError {
    refused(
        "review_changed",
        "The review changed since it was shown; look at it again",
    )
}

pub(super) fn batch_answer(spec: &str, answer: &str) -> Result<bool, CheckpointError> {
    if answer.strip_suffix(" missing") == Some(spec) {
        return Ok(false);
    }
    let parts: Vec<&str> = answer.split(' ').collect();
    let found = match parts.as_slice() {
        [object, kind, size] => {
            matches!(object.len(), 40 | 64)
                && object.bytes().all(|byte| byte.is_ascii_hexdigit())
                && !kind.is_empty()
                && kind.bytes().all(|byte| byte.is_ascii_lowercase())
                && !size.is_empty()
                && size.bytes().all(|byte| byte.is_ascii_digit())
        }
        _ => false,
    };
    if found {
        Ok(true)
    } else {
        Err(CheckpointError::Git(format!(
            "git cat-file --batch-check answered {answer:?} for {spec}"
        )))
    }
}

pub(super) fn status_files(
    storage: &Storage,
    id: &str,
    cwd: &str,
    home: &Path,
    root: &Path,
    manifest: &Manifest,
    view: &GitView,
) -> Result<CheckpointStatus, CheckpointError> {
    let foreign = foreign(storage, cwd, id, home)?;
    let display_root = resolve_cwd(cwd, home)?;
    let mut files = Vec::new();
    let mut revision = Sha256Text::default();
    let reviewed: BTreeSet<&String> = manifest.touched.intersection(&manifest.prepared).collect();
    for relative in reviewed {
        let source = manifest.source.get(relative).copied();
        let unwatched = source == Some(Source::Unwatched);
        let before_snap = manifest
            .before
            .get(relative)
            .ok_or_else(|| corrupt_original(relative))?;
        let before = storage.stored(id, relative, before_snap)?;
        let after_snap = manifest.after.get(relative);
        let after = match after_snap {
            Some(snap) => Some(storage.stored(id, relative, snap)?),
            None => None,
        };
        if !unwatched && after.as_ref().is_some_and(|after| before.same(after)) {
            continue;
        }
        let git = view.dirty.get(relative);
        if git.is_none()
            && ((manifest.tracked.contains(relative) && view.head_available.contains(relative))
                || view.in_head.contains(relative))
        {
            continue;
        }
        let current = worktree(root, relative)?;
        if before.same(&current) || (!unwatched && before.is_skipped()) {
            continue;
        }
        let source = match source {
            None => FileSource::Edit,
            Some(Source::Turn) => FileSource::Turn,
            Some(Source::Unwatched) => FileSource::Unwatched,
        };
        let open = manifest.is_open(relative) || manifest.turn.pending.contains(relative);
        let edited_outside = manifest.edited_outside.contains(relative);
        let changed_outside = manifest.changed_outside.contains(relative)
            || after.as_ref().is_some_and(|after| !after.same(&current));
        let no_receipt = manifest.no_receipt.contains(relative);
        let not_snapshotted = before.is_skipped() || after.as_ref().is_none_or(State::is_skipped);
        let other_session = foreign.may_hold(&canonical_path(&root.join(relative)));
        let undo_block = if open {
            Some(UndoBlock::InProgress)
        } else {
            match source {
                FileSource::Turn => Some(UndoBlock::ReviewOnly),
                FileSource::Unwatched | FileSource::Unknown => Some(UndoBlock::Unwatched),
                FileSource::Edit if no_receipt => Some(UndoBlock::NoReceipt),
                FileSource::Edit if edited_outside => Some(UndoBlock::EditedOutside),
                FileSource::Edit if changed_outside => Some(UndoBlock::ChangedOutside),
                FileSource::Edit if other_session => Some(UndoBlock::OtherSession),
                FileSource::Edit if not_snapshotted => Some(UndoBlock::NotSnapshotted),
                FileSource::Edit => None,
            }
        };
        let exact = source == FileSource::Edit && !no_receipt && !not_snapshotted;
        let saved = manifest.stats.get(relative);
        let status = saved
            .map(|stats| stats.status)
            .or_else(|| git.map(|file| file.status))
            .unwrap_or(if current == State::Missing {
                GitFileStatus::Deleted
            } else {
                GitFileStatus::Modified
            });
        let (additions, deletions) = match (saved, git) {
            (Some(stats), _) => (stats.additions, stats.deletions),
            (None, Some(file)) => (file.additions, file.deletions),
            (None, None) => (0, 0),
        };
        revision.add(relative);
        revision.add(&format!("{before_snap:?}|{after_snap:?}"));
        revision.add(&sha256(current.bytes()));
        revision.add(&format!("{:?}", manifest.segments.get(relative)));
        files.push(CheckpointFile {
            path: text(&display_root.join(relative)),
            relative: relative.clone(),
            status,
            additions,
            deletions,
            exact,
            undoable: undo_block.is_none(),
            source,
            edited_outside,
            changed_outside,
            undo_block,
        });
    }
    let capture_state = if !manifest.open.is_empty() || !manifest.turn.pending.is_empty() {
        CaptureState::Recording
    } else if manifest.turn.incomplete {
        CaptureState::Incomplete
    } else {
        CaptureState::Complete
    };
    for file in &files {
        revision.add(&format!(
            "{:?}{:?}{}{}{:?}",
            file.source, file.undo_block, file.additions, file.deletions, file.status
        ));
    }
    Ok(CheckpointStatus {
        revision: if files.is_empty() {
            String::new()
        } else {
            revision.finish()
        },
        files,
        capture_state,
        shared_turn: manifest.turn.shared,
    })
}

#[derive(Default)]
pub(super) struct Sha256Text {
    bytes: Vec<u8>,
}

impl Sha256Text {
    fn add(&mut self, part: &str) {
        self.bytes.extend_from_slice(part.as_bytes());
        self.bytes.push(0);
    }

    fn finish(self) -> String {
        sha256(&self.bytes)
    }
}
