use super::*;

pub(super) fn items(sections: &[Section], folded: &HashSet<String>) -> Vec<RailItem> {
    let mut items = Vec::new();
    let mut index = 0;
    while let Some(section) = sections.get(index) {
        let open = expanded(section, folded);
        if let SectionKind::Project { .. } = &section.kind {
            let end = index
                + 1
                + sections[index + 1..]
                    .iter()
                    .take_while(|section| matches!(&section.kind, SectionKind::Folder { .. }))
                    .count();
            let mut header = section.clone();
            header.cards.clear();
            section_items(&header, open, false, &mut items);
            if let Some(RailItem {
                item: Item::Header { counts, .. },
                ..
            }) = items.last_mut()
                && !open
            {
                *counts = project_counts(
                    sections[index + 1..end]
                        .iter()
                        .chain(std::iter::once(section))
                        .flat_map(|section| &section.cards),
                );
            }
            if open {
                for folder in &sections[index + 1..end] {
                    section_items(folder, expanded(folder, folded), true, &mut items);
                }
                let mut body = section.clone();
                body.kind = SectionKind::Flat;
                section_items(&body, true, false, &mut items);
            }
            index = end;
        } else {
            let next_boxed = sections.get(index + 1).is_some_and(Section::is_boxed);
            section_items(section, open, open || !next_boxed, &mut items);
            index += 1;
        }
    }
    items
}

pub(super) fn project_counts<'a>(cards: impl Iterator<Item = &'a Card>) -> Option<ProjectCounts> {
    let mut cards = cards.filter(|card| {
        matches!(
            card.indicator.kind,
            RowIndicatorKind::Needs | RowIndicatorKind::Unseen
        ) || shows_working(card)
            || (card.indicator.kind == RowIndicatorKind::Failed && card.unread_at.is_some())
    });
    let mut latest = cards.next()?;
    let mut counts = ProjectCounts {
        needs: 0,
        working: 0,
        failed: 0,
        done: 0,
        latest: latest.indicator.kind,
    };
    for card in std::iter::once(latest).chain(cards) {
        match card.indicator.kind {
            RowIndicatorKind::Needs => counts.needs += 1,
            RowIndicatorKind::Unseen => counts.done += 1,
            RowIndicatorKind::Failed => counts.failed += 1,
            _ => counts.working += 1,
        }
        if card.updated_at > latest.updated_at {
            latest = card;
        }
    }
    counts.latest = latest.indicator.kind;
    Some(counts)
}
