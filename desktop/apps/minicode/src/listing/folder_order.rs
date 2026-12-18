use minicode_app_client::rules::navigator::{NavigatorSection, SectionKind, SessionSort};
use minicode_app_client::rules::session_list::{ActivityEntry, order_sessions_by_activity};

pub(super) fn arrange<'a>(
    section: &mut NavigatorSection,
    sort: SessionSort,
    entry: impl Fn(usize) -> ActivityEntry<'a>,
) {
    if section.kind != SectionKind::Folder {
        return;
    }
    match sort {
        SessionSort::Project => section.rows.sort_by_key(|&index| {
            let entry = entry(index);
            (entry.priority, !entry.waiting)
        }),
        SessionSort::Priority => {
            let entries = section
                .rows
                .iter()
                .map(|&index| ActivityEntry {
                    pinned: false,
                    ..entry(index)
                })
                .collect::<Vec<_>>();
            section.rows = order_sessions_by_activity(&entries)
                .into_iter()
                .map(|index| section.rows[index])
                .collect();
        }
    }
}
