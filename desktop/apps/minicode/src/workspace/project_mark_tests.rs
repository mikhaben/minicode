use gpui::{Entity, TestAppContext, VisualTestContext};
use minicode_connection::minicode_protocol::sessions::ProjectIdentity;

use super::Workspace;
use super::narrow::tests::open;
use super::side_panel_tests::drawn;
use crate::sessions::{ProjectLook, ProjectRef};

const MARKS: [&str; 4] = [
    "project-mark-folder",
    "project-mark-icon-rocket",
    "project-mark-mascot-cat",
    "project-mark-logo",
];

fn identify(
    workspace: &Entity<Workspace>,
    identity: Option<ProjectIdentity>,
    cx: &mut VisualTestContext,
) {
    workspace.update(cx, |workspace, cx| {
        workspace.sessions.set_projects(
            None,
            vec![ProjectRef {
                id: "p".into(),
                cwd: "/work/p".into(),
                listed: true,
                look: ProjectLook {
                    identity,
                    icon: Some("rocket".into()),
                    mascot: Some("cat".into()),
                    color_index: Some(3),
                    ..ProjectLook::default()
                },
            }],
        );
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.run_until_parked();
}

fn marks_in(container: &'static str, cx: &mut VisualTestContext) -> Vec<&'static str> {
    let within = drawn(cx, container).unwrap_or_else(|| panic!("{container} is drawn"));
    MARKS
        .into_iter()
        .filter(|mark| {
            cx.debug_bounds(mark)
                .is_some_and(|bounds| within.contains(&bounds.center()))
        })
        .collect()
}

#[gpui::test]
fn the_rail_project_header_draws_the_chosen_identity_and_nothing_for_none(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    let header = "rail-header-project:/work/p";
    for (identity, expected) in [
        (None, Vec::<&str>::new()),
        (Some(ProjectIdentity::None), Vec::new()),
        (Some(ProjectIdentity::Unknown), Vec::new()),
        (Some(ProjectIdentity::Logo), Vec::new()),
        (
            Some(ProjectIdentity::Icon),
            vec!["project-mark-icon-rocket"],
        ),
        (
            Some(ProjectIdentity::Mascot),
            vec!["project-mark-mascot-cat"],
        ),
    ] {
        identify(&workspace, identity, cx);
        assert_eq!(marks_in(header, cx), expected, "{identity:?}");
    }
}
