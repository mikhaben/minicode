use std::cell::Cell;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
use objc2_foundation::NSString;

thread_local! {
    static SHOWN: Cell<u32> = const { Cell::new(0) };
}

pub(crate) fn set_dock_badge(count: u32) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let previous = SHOWN.replace(count);
    let app = NSApplication::sharedApplication(mtm);
    let tile = app.dockTile();
    let label = crate::dock_badge_label(count);
    tile.setShowsApplicationBadge(label.is_some());
    tile.setBadgeLabel(label.map(|label| NSString::from_str(&label)).as_deref());
    tile.display();
    if count > previous && !app.isActive() {
        app.requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
    }
}
