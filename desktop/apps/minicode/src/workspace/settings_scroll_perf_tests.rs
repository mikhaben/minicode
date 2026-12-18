use super::animation_perf_tests::swipe;
use crate::settings::appearance::Preferences;
use crate::settings::runtime::SettingsRuntime;
use crate::settings::view::{SettingsTarget, SettingsView};
use gpui::{AnyWindowHandle, AppContext, Entity};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

const PAGES: &[&str] = &[
    "appearance",
    "chat",
    "general",
    "keybindings",
    "permissions",
    "mcp",
    "skills",
    "inbox",
    "archive",
    "accounts",
    "clis",
    "machines",
];
const STEADY_FRAMES: u32 = 30;
const PHOTO_SIZE: (u32, u32) = (2400, 1600);

struct World {
    capture: minicode_launch::headless::Capture,
    window: AnyWindowHandle,
    view: Entity<SettingsView>,
    _root: tempfile::TempDir,
    _server: crate::support::MockServer,
    _runtime: tokio::runtime::Runtime,
}

fn photo(runtime: &SettingsRuntime) -> String {
    std::fs::create_dir_all(&runtime.backgrounds).expect("photo directory");
    let path = runtime.backgrounds.join("swipe-photo.png");
    image::RgbaImage::from_fn(PHOTO_SIZE.0, PHOTO_SIZE.1, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255])
    })
    .save(&path)
    .expect("synthetic chat background");
    path.to_string_lossy().into_owned()
}

fn settings_on(page: &'static str) -> World {
    let server = crate::support::serve("stress");
    let root = tempfile::tempdir().expect("synthetic settings");
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        let settings = cx.global::<SettingsRuntime>().clone();
        let prefs = Preferences {
            background_path: photo(&settings),
            ..Preferences::default()
        };
        prefs
            .save(&mut settings.store.borrow_mut())
            .expect("chat background preference");
    });
    let staged = Rc::new(RefCell::new(None));
    let slot = staged.clone();
    let handle = runtime.handle().clone();
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    capture.open(
        gpui::WindowAppearance::Dark,
        move |_, cx: &mut gpui::Context<SettingsView>| {
            let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
            let machine = crate::machine::Machine::local(machines, source, cx);
            let settings = cx.global::<SettingsRuntime>().clone();
            let mut view = SettingsView::new(
                vec![SettingsTarget {
                    name: "This Mac".into(),
                    machine,
                }],
                settings.store,
                settings.shortcuts,
                cx,
            );
            view.select(page.into(), cx);
            *slot.borrow_mut() = Some(cx.entity());
            view
        },
    );
    let view = staged.borrow().clone().expect("settings view");
    let mut last = None;
    let mut steady = 0;
    capture
        .until(page, |app| {
            let extent = app.update(|cx| view.read(cx).scroll_extent());
            steady = if last == Some(extent) { steady + 1 } else { 0 };
            last = Some(extent);
            steady >= STEADY_FRAMES
        })
        .expect("the page reaches its full height");
    if let Ok(out) = std::env::var("SETTINGS_SWIPE_OUT") {
        std::fs::create_dir_all(&out).expect("capture directory");
        capture.save_png(&std::path::Path::new(&out).join(format!("{page}.png")));
    }
    let window = capture.app().update(|cx| cx.windows()[0]);
    World {
        capture,
        window,
        view,
        _root: root,
        _server: server,
        _runtime: runtime,
    }
}

#[test]
#[ignore = "optimized off-screen trackpad swipe through Settings pages on the mock stress world; run explicitly with --release --ignored --nocapture"]
fn swipe_through_settings_pages() {
    let only = std::env::var("SETTINGS_SWIPE_PAGE").ok();
    for page in PAGES
        .iter()
        .filter(|page| only.as_deref().is_none_or(|only| only == **page))
    {
        let mut world = settings_on(page);
        let extent = world
            .capture
            .app()
            .update(|cx| world.view.read(cx).scroll_extent());
        let pointer = gpui::point(gpui::px(900.), gpui::px(450.));
        let mut line = json!({
            "surface": "minicode-settings-swipe",
            "page": page,
            "scroll_extent_px": extent,
        });
        line.as_object_mut().expect("a report object").extend(swipe(
            world.capture.app(),
            world.window,
            pointer,
        ));
        eprintln!("{line}");
    }
}
