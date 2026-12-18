use std::collections::HashMap;
use std::sync::Arc;

use minicode_protocol::sessions::{
    Block, HostSession, HostSessionSummary, SessionAppend, SessionSync, SessionsListEvent,
};

#[derive(Debug, PartialEq)]
pub enum Applied {
    Next(Box<HostSession>),
    Resubscribe,
}

#[derive(Debug, PartialEq)]
pub enum Synced {
    Applied,
    Resubscribe,
}

pub fn apply_session_sync_to(known: &mut Option<HostSession>, sync: SessionSync) -> Synced {
    let sparse = match (&*known, &sync) {
        (
            Some(known),
            SessionSync::Delta {
                base,
                block_ids: None,
                blocks,
                appends,
                ..
            },
        ) if known.revision == *base => sparse_delta(&known.session.blocks, blocks, appends),
        (Some(known), SessionSync::Unchanged { revision }) if known.revision == *revision => {
            return Synced::Applied;
        }
        _ => None,
    };
    if let Some(patches) = sparse {
        let Ok(patches) = patches else {
            return Synced::Resubscribe;
        };
        let SessionSync::Delta { mut value, .. } = sync else {
            unreachable!()
        };
        let mut blocks = std::mem::take(
            &mut known
                .as_mut()
                .expect("sparse patches require a known base session")
                .session
                .blocks,
        );
        for (index, block) in patches {
            blocks[index] = block;
        }
        value.session.blocks = blocks;
        *known = Some(value);
        return Synced::Applied;
    }
    match apply_session_sync(known.as_ref(), sync) {
        Applied::Next(next) => {
            *known = Some(*next);
            Synced::Applied
        }
        Applied::Resubscribe => Synced::Resubscribe,
    }
}

fn recent_position(blocks: &[Arc<Block>], id: &str, budget: &mut usize) -> Option<Option<usize>> {
    for (index, block) in blocks.iter().enumerate().rev() {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        if block.id() == id {
            return Some(Some(index));
        }
    }
    Some(None)
}

type Patches = Vec<(usize, Arc<Block>)>;

fn sparse_delta(
    known: &[Arc<Block>],
    changed: &[Arc<Block>],
    appends: &[SessionAppend],
) -> Option<Result<Patches, ()>> {
    let mut budget = known.len();
    let mut updates: HashMap<&str, (Option<usize>, Arc<Block>)> = HashMap::new();
    for block in changed {
        let position = recent_position(known, block.id(), &mut budget)?;
        updates.insert(block.id(), (position, block.clone()));
    }
    for append in appends {
        let (_, block) = match updates.entry(append.block_id.as_str()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let Some(position) = recent_position(known, &append.block_id, &mut budget)? else {
                    return Some(Err(()));
                };
                entry.insert((Some(position), known[position].clone()))
            }
        };
        let Some(next) = appended(block, append) else {
            return Some(Err(()));
        };
        *block = next;
    }
    Some(Ok(updates
        .into_values()
        .filter_map(|(position, block)| position.map(|position| (position, block)))
        .collect()))
}

fn appendable_text(block: &mut Block) -> Option<&mut String> {
    match block {
        Block::Assistant(block) => Some(&mut block.text),
        Block::Reasoning(block) => Some(&mut block.text),
        _ => None,
    }
}

fn appended(block: &Arc<Block>, append: &SessionAppend) -> Option<Arc<Block>> {
    let mut owned = (**block).clone();
    let text = appendable_text(&mut owned)?;
    if text.encode_utf16().count() as u64 != append.from {
        return None;
    }
    text.push_str(&append.append);
    Some(Arc::new(owned))
}

pub fn apply_session_sync(known: Option<&HostSession>, sync: SessionSync) -> Applied {
    let (base, value, block_ids, changed, appends) = match sync {
        SessionSync::Snapshot { value, .. } => return Applied::Next(Box::new(value)),
        SessionSync::Unchanged { revision } => {
            return match known {
                Some(known) if known.revision == revision => Applied::Next(Box::new(known.clone())),
                _ => Applied::Resubscribe,
            };
        }
        SessionSync::Unknown => return Applied::Resubscribe,
        SessionSync::Delta {
            base,
            value,
            block_ids,
            blocks,
            appends,
        } => (base, value, block_ids, blocks, appends),
    };
    let Some(known) = known.filter(|known| known.revision == base) else {
        return Applied::Resubscribe;
    };
    let mut blocks: HashMap<&str, Arc<Block>> = known
        .session
        .blocks
        .iter()
        .map(|block| (block.id(), block.clone()))
        .collect();
    for block in &changed {
        blocks.insert(block.id(), block.clone());
    }
    for append in appends {
        let Some(block) = blocks.get_mut(append.block_id.as_str()) else {
            return Applied::Resubscribe;
        };
        let Some(next) = appended(block, &append) else {
            return Applied::Resubscribe;
        };
        *block = next;
    }
    let original = known
        .session
        .blocks
        .iter()
        .filter(|_| block_ids.is_none())
        .map(|block| block.id());
    let explicit = block_ids.as_ref().into_iter().flatten().map(String::as_str);
    let mut ordered = Vec::with_capacity(
        block_ids
            .as_ref()
            .map_or(known.session.blocks.len(), Vec::len),
    );
    for id in explicit.chain(original) {
        match blocks.get(id) {
            Some(block) => ordered.push(block.clone()),
            None => return Applied::Resubscribe,
        }
    }
    let mut next = value;
    next.session.blocks = ordered;
    Applied::Next(Box::new(next))
}

#[derive(Debug, PartialEq)]
pub enum ListApplied {
    Applied,
    Resubscribe,
}

pub fn apply_session_list_event(
    rows: &mut Vec<HostSessionSummary>,
    event: SessionsListEvent,
) -> ListApplied {
    match event {
        SessionsListEvent::Remove { session_id } => rows.retain(|row| row.id != session_id),
        SessionsListEvent::Upsert { session } => {
            match rows.iter_mut().find(|row| row.id == session.id) {
                Some(row) => *row = *session,
                None => rows.push(*session),
            }
        }
        SessionsListEvent::Unknown => return ListApplied::Resubscribe,
    }
    ListApplied::Applied
}
