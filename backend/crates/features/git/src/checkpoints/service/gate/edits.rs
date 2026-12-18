use super::*;

pub(super) fn line_counts(before: &State, after: &State) -> Option<(u64, u64)> {
    if before.is_skipped() || after.is_skipped() {
        return None;
    }
    if before.bytes().contains(&0) || after.bytes().contains(&0) {
        return None;
    }
    let old = String::from_utf8_lossy(before.bytes());
    let new = String::from_utf8_lossy(after.bytes());
    let diff = similar::TextDiff::configure()
        .timeout(COUNT_TIMEOUT)
        .diff_lines(old.as_ref(), new.as_ref());
    let (mut additions, mut deletions) = (0u64, 0u64);
    for change in diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Insert => additions += 1,
            similar::ChangeTag::Delete => deletions += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    Some((additions, deletions))
}

pub(super) fn count(
    storage: &Storage,
    id: &str,
    manifest: &mut Manifest,
    relative: &str,
) -> Result<(), CheckpointError> {
    let (Some(first), Some(last)) = (manifest.before.get(relative), manifest.after.get(relative))
    else {
        return Ok(());
    };
    let status = match (first, last) {
        (Snap::Missing, _) => GitFileStatus::Added,
        (_, Snap::Missing) => GitFileStatus::Deleted,
        _ => GitFileStatus::Modified,
    };
    let pairs: Vec<(State, State)> = match manifest.segments.get(relative) {
        Some(segments) => segments
            .iter()
            .map(|segment| {
                Ok((
                    storage.stored_cas(id, &segment.before)?,
                    storage.stored_cas(id, &segment.after)?,
                ))
            })
            .collect::<Result<_, CheckpointError>>()?,
        None => vec![(
            storage.stored(id, relative, first)?,
            storage.stored(id, relative, last)?,
        )],
    };
    let (mut additions, mut deletions) = (0, 0);
    for (before, after) in &pairs {
        match line_counts(before, after) {
            Some((added, removed)) => {
                additions += added;
                deletions += removed;
            }
            None => {
                manifest.stats.remove(relative);
                return Ok(());
            }
        }
    }
    manifest.stats.insert(
        relative.to_owned(),
        Stats {
            status,
            additions,
            deletions,
        },
    );
    Ok(())
}

pub(super) struct Observed {
    pub(super) before: State,
    pub(super) after: State,
    pub(super) changed_outside: bool,
    pub(super) no_receipt: bool,
}

pub(super) fn record_edit(
    storage: &Storage,
    id: &str,
    manifest: &mut Manifest,
    relative: &str,
    seen: Observed,
) -> Result<bool, CheckpointError> {
    if !manifest.touched.contains(relative) && manifest.touched.len() >= MAX_SNAPSHOT_FILES {
        return Ok(false);
    }
    let before_cas = storage.save_cas(id, &seen.before)?;
    let after_cas = storage.save_cas(id, &seen.after)?;
    match (manifest.before.get(relative), manifest.after.get(relative)) {
        (Some(first), Some(last)) if !manifest.source.contains_key(relative) => {
            let (first, last) = (first.clone(), last.clone());
            let mut segments = manifest.segments.remove(relative).unwrap_or_else(|| {
                vec![Segment {
                    before: first,
                    after: last,
                }]
            });
            let continues = match segments.last() {
                Some(segment) => storage.stored_cas(id, &segment.after)?.same(&seen.before),
                None => false,
            };
            if continues {
                if let Some(segment) = segments.last_mut() {
                    segment.after = after_cas.clone();
                }
            } else if segments.len() >= MAX_FILE_SEGMENTS {
                tracing::warn!(
                    event = "checkpoints.gate",
                    subsystem = "checkpoints",
                    outcome = "limit_exceeded",
                    session = %id,
                    "{}",
                    LimitExceeded {
                        name: "max_file_segments",
                        limit: MAX_FILE_SEGMENTS as u64,
                        actual: segments.len() as u64 + 1,
                    }
                );
                manifest.segments.insert(relative.to_owned(), segments);
                manifest
                    .source
                    .insert(relative.to_owned(), Source::Unwatched);
                manifest.after.insert(relative.to_owned(), after_cas);
                return Ok(true);
            } else {
                manifest.edited_outside.insert(relative.to_owned());
                segments.push(Segment {
                    before: before_cas,
                    after: after_cas.clone(),
                });
            }
            manifest.segments.insert(relative.to_owned(), segments);
        }
        _ => {
            manifest.release(relative);
            manifest
                .before
                .insert(relative.to_owned(), before_cas.clone());
            manifest.segments.insert(
                relative.to_owned(),
                vec![Segment {
                    before: before_cas,
                    after: after_cas.clone(),
                }],
            );
        }
    }
    manifest.after.insert(relative.to_owned(), after_cas);
    manifest.touched.insert(relative.to_owned());
    manifest.prepared.insert(relative.to_owned());
    if seen.changed_outside {
        manifest.changed_outside.insert(relative.to_owned());
    } else {
        manifest.changed_outside.remove(relative);
    }
    if seen.no_receipt {
        manifest.no_receipt.insert(relative.to_owned());
    }
    manifest.turn.gated.insert(relative.to_owned());
    count(storage, id, manifest, relative)?;
    Ok(true)
}

pub(super) fn record_unwatched(
    storage: &Storage,
    id: &str,
    manifest: &mut Manifest,
    relative: &str,
    before: Option<State>,
    live: &State,
) -> Result<(), CheckpointError> {
    if !manifest.touched.contains(relative) && manifest.touched.len() >= MAX_SNAPSHOT_FILES {
        return Ok(());
    }
    if !manifest.before.contains_key(relative) {
        let before = match before {
            Some(before) => before,
            None => match manifest.turn.start.get(relative) {
                Some(snap) => storage.stored_cas(id, snap)?,
                None => State::Skipped,
            },
        };
        manifest
            .before
            .insert(relative.to_owned(), storage.save_cas(id, &before)?);
    }
    manifest
        .after
        .insert(relative.to_owned(), storage.save_cas(id, live)?);
    manifest
        .source
        .insert(relative.to_owned(), Source::Unwatched);
    manifest.segments.remove(relative);
    manifest.touched.insert(relative.to_owned());
    manifest.prepared.insert(relative.to_owned());
    manifest.turn.gated.insert(relative.to_owned());
    manifest.turn.incomplete = true;
    count(storage, id, manifest, relative)?;
    Ok(())
}
