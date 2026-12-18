use super::*;
use crate::session_view::scroll_perf_tests::bench;
use serde_json::json;

const PROJECTS: [(&str, usize); 7] = [
    ("birch-notes", 3),
    ("hill-kit", 1),
    ("mesa", 4),
    ("orchard-notes", 0),
    ("ridge-kit", 0),
    ("willow-notes", 0),
    ("zephyr-notes", 0),
];

fn mushroom(pixel: [u8; 4]) -> bool {
    pixel[0] > 200 && pixel[1] > 150 && pixel[2] < 90
}

fn seams(image: &image::RgbaImage, scale: f32) -> Vec<(u32, u32)> {
    let right = (40. * scale) as u32;
    let rows = (0..image.height())
        .filter(|&y| (0..right).any(|x| mushroom(image.get_pixel(x, y).0)))
        .collect::<Vec<_>>();
    let mut clusters: Vec<(u32, u32)> = Vec::new();
    for y in rows {
        match clusters.last_mut() {
            Some((_, last)) if y - *last <= (2. * scale) as u32 => *last = y,
            _ => clusters.push((y, y)),
        }
    }
    let mut found = Vec::new();
    for (top, bottom) in clusters {
        let columns = (0..right)
            .filter(|&x| (top..=bottom).any(|y| mushroom(image.get_pixel(x, y).0)))
            .collect::<Vec<_>>();
        let centre = (columns[0] + columns[columns.len() - 1]) / 2;
        if let Some(gap) = (top..=bottom).find(|&y| !mushroom(image.get_pixel(centre, y).0)) {
            found.push((top, gap));
        }
    }
    found
}

type Seams = Vec<(f32, bool, f32, Vec<(u32, u32)>)>;

#[test]
#[ignore = "off-screen capture of sample rail mascots; MASCOT_CAPTURE_OUT saves the frames"]
fn capture_sample_mascots_in_the_rail() {
    let mut report = Vec::new();
    for zoom in [1.0, 1.1] {
        rail_seams(zoom, &mut report);
    }
    assert!(
        report.is_empty(),
        "mushroom seams (zoom, folded, offset, seams): {report:?}"
    );
}

fn hill_kit_color() -> u32 {
    match minicode_app_client::rules::appearance::resolve_project_appearance(
        "/synthetic/hill-kit",
        Default::default(),
    )
    .color
    {
        minicode_app_client::rules::appearance::Paint::Palette(index) => index as u32,
        minicode_app_client::rules::appearance::Paint::Custom(_) => {
            unreachable!("hill-kit takes a palette colour")
        }
    }
}

fn rail_seams(zoom: f32, report: &mut Seams) {
    let data = tempfile::tempdir().expect("isolated preferences");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture
        .app()
        .update(|cx| crate::settings::runtime::init(data.path(), cx));
    let settings = DeviceSettings::load(data.path());
    let window = capture
        .app()
        .open_window(bench::VIEWPORT, |_, cx| {
            cx.new(|cx| Workspace::new(None, settings, None, None, false, cx))
        })
        .expect("off-screen Workspace");
    capture
        .app()
        .update_window(window.into(), |_, window, cx| {
            window.set_content_zoom(zoom, cx)
        })
        .expect("zoom the window");
    bench::settle(&mut capture, window.into());
    window
        .update(capture.app(), |workspace, _, cx| {
            workspace.environment_id = Some("synthetic".into());
            workspace.shown_connection = ConnectionState::Connected;
            workspace.sessions = crate::sessions::SessionList::new(
                PROJECTS
                    .iter()
                    .map(|(name, _)| crate::sessions::ProjectRef {
                        id: (*name).into(),
                        cwd: format!("/synthetic/{name}"),
                        listed: true,
                        look: if *name == "birch-notes" {
                            crate::sessions::ProjectLook {
                                mascot: Some("mushroom".into()),
                                identity: Some(
                                    minicode_connection::minicode_protocol::sessions::ProjectIdentity::Mascot,
                                ),
                                color_index: Some(hill_kit_color()),
                                ..Default::default()
                            }
                        } else {
                            Default::default()
                        },
                    })
                    .collect(),
            );
            for (name, count) in PROJECTS {
                let summaries = (0..count)
                    .map(|index| {
                        json!({"id":format!("{name}-{index}"), "projectId":name,
                        "revision":1, "status":"idle", "createdAt":1, "updatedAt":2,
                        "title":format!("{name} session {index}"), "harness":"claude",
                        "cwd":format!("/synthetic/{name}"), "model":"claude:opus",
                        "runtimeMode":"supervised"})
                    })
                    .collect::<Vec<_>>();
                workspace
                    .sessions
                    .apply_snapshot(
                        name,
                        serde_json::from_value(json!(summaries)).expect("session summaries"),
                    )
                    .expect("synthetic project exists");
            }
            workspace.set_session_sort(
                minicode_app_client::rules::navigator::SessionSort::Project,
                cx,
            );
            workspace.refresh_rail(cx);
            cx.notify();
        })
        .expect("seed the rail");
    let out = std::env::var_os("MASCOT_CAPTURE_OUT").map(std::path::PathBuf::from);
    for folded in [false, true] {
        if folded {
            window
                .update(capture.app(), |workspace, _, cx| {
                    workspace.fold_all_projects(cx)
                })
                .expect("fold every project");
        }
        for step in 0..32 {
            let offset = step as f32 / 16.;
            window
                .update(capture.app(), |workspace, _, cx| {
                    workspace.rail.state().scroll_to(gpui::ListOffset {
                        item_ix: 0,
                        offset_in_item: px(offset),
                    });
                    cx.notify();
                })
                .expect("scroll the rail");
            bench::settle(&mut capture, window.into());
            let scale = capture
                .app()
                .update_window(window.into(), |_, window, _| window.scale_factor())
                .expect("scale");
            let image = capture
                .app()
                .capture_screenshot(window.into())
                .expect("rail image");
            let found = seams(&image, scale);
            if let Some(dir) = &out
                && (step == 0 || !found.is_empty())
            {
                std::fs::create_dir_all(dir).expect("capture folder");
                image
                    .save(dir.join(format!(
                        "rail-z{}-f{}-{step}.png",
                        (zoom * 100.).round(),
                        u8::from(folded)
                    )))
                    .expect("save capture");
            }
            if !found.is_empty() {
                report.push((zoom, folded, offset, found));
            }
        }
    }
}
