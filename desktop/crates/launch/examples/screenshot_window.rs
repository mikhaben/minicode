use gpui::{Context, IntoElement, ParentElement, Render, Rgba, Styled, Window, div, px};
use minicode_launch::{AppIdentity, Launch, capture_when_sized, launch_or_exit, run_with};
use minicode_platform::glass::{self, BLUR_DEFAULT, Glass};
use minicode_platform::{TrafficLights, place_traffic_lights};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

const APP: AppIdentity = AppIdentity {
    title: "Screenshot window",
    data_folder: "minicode-screenshot-window-example",
    last_window_quits: true,
    app_owns_titlebar_drag: false,
};
const RAIL_WIDTH: f32 = 260.;
const GLASS_OPACITY: f64 = 0.91;

struct Shell {
    pane: gpui::Hsla,
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .child(div().w(px(RAIL_WIDTH)).h_full())
            .child(div().flex_1().h_full().bg(self.pane))
    }
}

fn capture(launch: &Launch, window: &mut Window) {
    let Some(screenshot) = launch.screenshot.clone() else {
        return;
    };
    capture_when_sized(
        window,
        move |window, cx| match minicode_ui::screenshot::save_png(window, &screenshot.out) {
            Ok(()) => cx.quit(),
            Err(error) => {
                eprintln!("screenshot_window: {error}");
                std::process::exit(1);
            }
        },
    );
}

fn main() {
    let launch = launch_or_exit(&APP);
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    let tint: Rgba = theme.bg.into();
    let pane = theme.surface_panel;
    run_with(APP, launch, None, (), move |launch, window, cx| {
        cx.defer_in(window, move |_, window, _| {
            place_traffic_lights(window, TrafficLights::MINICODE);
            glass::enable(
                window,
                Glass {
                    tint,
                    opacity: GLASS_OPACITY,
                    blur: BLUR_DEFAULT,
                },
            );
        });
        capture(&launch, window);
        Shell { pane }
    });
}
