use std::path::PathBuf;

use gpui::{point, px};

use super::narrow::NarrowMenu;
use super::project_identity_capture_tests::open;

#[test]
#[ignore = "off-screen session and filter menus; set POPUP_CAPTURE_OUT to a scratch directory"]
fn capture_rail_popups() {
    let out = PathBuf::from(std::env::var("POPUP_CAPTURE_OUT").expect("POPUP_CAPTURE_OUT"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    let mut shots = open(&out);
    let session = shots.capture.app().update(|cx| {
        shots
            .workspace
            .read(cx)
            .sessions
            .projects()
            .iter()
            .flat_map(|project| &project.rows)
            .map(|row| row.id.clone())
            .next()
            .expect("the demo world lists a session")
    });
    shots.act(|workspace, _, cx| {
        workspace.open_session_menu(&session, point(px(120.), px(140.)), cx)
    });
    shots.save("session-menu");
    shots.act(|workspace, _, cx| {
        workspace.close_session_menu(cx);
        workspace.toggle_narrow_menu(NarrowMenu::Filter, cx);
    });
    shots.save("filter-menu");
    shots.act(|workspace, _, cx| workspace.toggle_narrow_menu(NarrowMenu::Group, cx));
    shots.save("sort-menu");
    shots.act(|workspace, window, cx| {
        workspace.toggle_narrow_menu(NarrowMenu::Group, cx);
        workspace.open_palette(crate::palette::Mode::All, window, cx);
    });
    let typed = minicode_launch::parity::parse_actions(
        &serde_json::json!([{ "type": "a", "into_id": "minicode-palette-search" }]).to_string(),
    )
    .expect("the palette query");
    shots
        .capture
        .replay("palette query", typed)
        .expect("the palette takes the query");
    shots.save("palette");
}
