use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext, Context, Entity, IntoElement, Render, Window, WindowAppearance};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
use minicode_launch::Screenshot;
use minicode_launch::headless::Capture;
use minicode_launch::parity::parse_actions;
use serde_json::{Value, json};

use crate::app::{MainWindow, client_options, main_shell};
use crate::machine::Machine;
use crate::support;

struct Root(Entity<crate::offline::Shell>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

fn replay(capture: &mut Capture, name: &str, actions: Value) {
    let actions = parse_actions(&actions.to_string()).expect("native file actions");
    if let Err(error) = capture.replay(name, actions) {
        let directory =
            PathBuf::from(std::env::var("EXPLORER_CAPTURE_OUT").expect("capture output"));
        capture.save_failure(&directory);
        panic!("{error:?}");
    }
}

fn bitmap() -> String {
    let pixels: Vec<u8> = (0..256 * 256)
        .flat_map(|pixel| {
            if (pixel % 256 / 32 + pixel / 256 / 32) % 2 == 0 {
                [32, 96, 127]
            } else {
                [127, 96, 32]
            }
        })
        .collect();
    let mut bytes = Vec::new();
    image::codecs::bmp::BmpEncoder::new(&mut bytes)
        .encode(&pixels, 256, 256, image::ExtendedColorType::Rgb8)
        .expect("the synthetic checkerboard encodes");
    String::from_utf8(bytes).expect("the BMP fixture has only ASCII bytes")
}

#[test]
#[ignore = "off-screen Explorer proof; set EXPLORER_CAPTURE_OUT to a scratch directory"]
fn capture_explorer_file_kinds() {
    let out = PathBuf::from(std::env::var("EXPLORER_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let control = support::mock_fault::FaultControl::open(runtime.handle(), &server);
    let root = "/Users/demo/code/minicode";
    control.call::<FilesWriteText>(WriteTextParams {
        path: format!("{root}/README.md"),
        content: "# Release Notes\n\nSetup, installation and release procedures across macOS and Linux desktops with a long top paragraph that reaches the right edge cleanly.\n\n## Highlights\n\n- Compact floating Preview/Source pill\n- Full-tab Markdown and SVG previews\n- Source-only HTML editing with explicit Open in Default Browser\n\n```sh\npnpm install --frozen-lockfile\n```\n".into(),
        expected: None,
    });
    control.call::<FilesWriteText>(WriteTextParams {
        path: format!("{root}/long-top.md"),
        content: "Setup, installation and release procedures across macOS and Linux desktops with a very long first line that extends across the full width of the editor right up to the floating pill.\n\n## Details\n\n- Top-right text remains readable and selectable when line 1 reaches the pill.\n".into(),
        expected: None,
    });
    control.call::<FilesWriteText>(WriteTextParams {
        path: format!("{root}/icon.svg"),
        content: "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"240\" height=\"160\">\n  <rect width=\"240\" height=\"160\" rx=\"24\" fill=\"goldenrod\"/>\n  <circle cx=\"120\" cy=\"80\" r=\"48\" fill=\"white\"/>\n</svg>\n".into(),
        expected: None,
    });
    control.call::<FilesWriteText>(WriteTextParams {
        path: format!("{root}/report.html"),
        content: "<!doctype html>\n<html>\n  <head>\n    <title>Build Report</title>\n  </head>\n  <body>\n    <h1>Build Report</h1>\n    <p>All checks passed.</p>\n    <script>alert(1)</script>\n  </body>\n</html>\n".into(),
        expected: None,
    });
    control.call::<FilesWriteText>(WriteTextParams {
        path: format!("{root}/assets/checker.bmp"),
        content: bitmap(),
        expected: None,
    });
    let data = tempfile::tempdir().expect("an isolated data root");
    let state = "minicode-view-files-editor-demo";
    let parity = minicode_launch::parity_state(state).expect("the editor capture state");
    crate::device::seed_parity_settings(data.path(), &parity.storage).expect("synthetic settings");
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture
        .app()
        .update(|cx| crate::settings::runtime::init(data.path(), cx));
    let staged = Rc::new(Cell::new(false));
    let done = staged.clone();
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let handle = runtime.handle().clone();
    let data_root = data.path().to_owned();
    let shot = Screenshot {
        state: state.into(),
        out: out.join("stage.png"),
        actions: parse_actions(r#"[{"wait_id":"files-tree"}]"#).expect("Explorer readiness"),
    };
    capture.open(WindowAppearance::Dark, move |window, cx| {
        let machines = cx.new(|_| Machines::new(handle, client_options()));
        let machine = Machine::local(machines, source, cx);
        let shell = cx.new(|cx| {
            main_shell(
                MainWindow {
                    machine: Some(machine),
                    data_root,
                    screenshot: Some(shot),
                    drive: None,
                    glass: false,
                    global_hotkey: false,
                    notifications: crate::notifications::host::Effects::silent(),
                },
                window,
                cx,
            )
        });
        shell.read(cx).workspace.clone().update(cx, |workspace, _| {
            workspace.when_staged(move |_, _| done.set(true));
        });
        Root(shell)
    });
    capture.stage(&staged, state);
    replay(
        &mut capture,
        "dismiss fixture updates",
        json!([
            { "click_id": "harness-updates-dismiss" },
            { "click_id": "approval-toast-[\"mock-remote\",\"session-rich\"]:question:question-demo-dismiss" }
        ]),
    );
    capture.save_png(&out.join("stage.png"));
    let row = format!("file-row-{root}/report.html");
    let window = capture.app().update(|cx| cx.windows()[0]);
    capture
        .app()
        .update_window(window, |_, window, cx| {
            minicode_ui::locator::start_locating(cx);
            let frame = minicode_ui::locator::fresh_frame(window, cx);
            minicode_ui::locator::stop_locating(cx);
            let position = frame
                .iter()
                .find(|located| located.id.as_deref() == Some(row.as_str()))
                .map(|located| located.bounds.center())
                .expect("the report.html row is drawn");
            for input in [
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Right,
                    position,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: gpui::MouseButton::Right,
                    position,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                }),
            ] {
                window.dispatch_event(input, cx);
            }
        })
        .expect("the capture window is open");
    capture.settle("file menu");
    capture.save_png(&out.join("file-menu.png"));
    replay(
        &mut capture,
        "close the file menu",
        json!([{ "key": "Escape" }]),
    );
    replay(
        &mut capture,
        "Markdown preview",
        json!([
            { "click_id": format!("file-row-{root}/README.md") },
            { "wait_id": "file-editor" },
            { "click_id": "approval-toast-session-rich:question:question-demo-dismiss" }
        ]),
    );
    capture.settle("Markdown preview");
    capture.save_png(&out.join("md-preview.png"));
    capture.save_locators(&out.join("md-preview.json"));
    replay(
        &mut capture,
        "Markdown source",
        json!([{ "click_label": "Source" }, { "wait_id": "file-editor" }]),
    );
    capture.settle("Markdown source");
    capture.save_png(&out.join("md-source.png"));
    capture.save_locators(&out.join("md-source.json"));
    replay(
        &mut capture,
        "Markdown long first line",
        json!([
            { "click_id": format!("file-row-{root}/long-top.md") },
            { "wait_id": "file-editor" }
        ]),
    );
    capture.settle("Markdown long first line");
    capture.save_png(&out.join("md-long-source.png"));
    replay(
        &mut capture,
        "Markdown preview restore",
        json!([{ "click_label": "Preview" }, { "wait_id": "file-editor" }]),
    );
    capture.settle("Markdown long preview");
    capture.save_png(&out.join("md-long-preview.png"));
    replay(
        &mut capture,
        "SVG source",
        json!([
            { "click_id": format!("file-row-{root}/icon.svg") },
            { "wait_id": "file-editor" }
        ]),
    );
    capture.settle("SVG source");
    capture.save_png(&out.join("svg-source.png"));
    capture.save_locators(&out.join("svg-source.json"));
    replay(
        &mut capture,
        "SVG preview",
        json!([{ "click_label": "Preview" }, { "wait_id": "file-editor" }]),
    );
    capture.settle("SVG preview");
    capture.save_png(&out.join("svg-preview.png"));
    replay(
        &mut capture,
        "HTML source",
        json!([
            { "click_id": format!("file-row-{root}/report.html") },
            { "wait_id": "file-editor" }
        ]),
    );
    capture.settle("HTML source");
    capture.save_png(&out.join("html-source.png"));
    capture.save_locators(&out.join("html-source.json"));
    replay(
        &mut capture,
        "raster image",
        json!([
            { "click_id": format!("file-row-{root}/assets") },
            { "click_id": format!("file-row-{root}/assets/checker.bmp") },
            { "wait_id": "image-file-picture" }
        ]),
    );
    capture.settle("raster image");
    capture.save_png(&out.join("image.png"));
    capture.save_locators(&out.join("image.json"));
    replay(
        &mut capture,
        "binary file",
        json!([
            { "click_id": format!("file-row-{root}/assets/archive.bin") },
            { "wait_id": "file-unreadable" }
        ]),
    );
    capture.settle("binary file");
    capture.save_png(&out.join("binary.png"));
    capture.save_locators(&out.join("binary.json"));
}
