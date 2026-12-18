use std::process::ExitCode;

use gpui::{
    AppContext, Bounds, Context, IntoElement, Render, Styled, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, px, size, white,
};
use minicode_platform::{ButtonFrame, TrafficLights, place_traffic_lights, traffic_light_frames};

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(white())
    }
}

fn expected(lights: TrafficLights) -> Option<[f64; 3]> {
    match lights {
        TrafficLights::Pinned { .. } => Some([12., 32., 52.]),
        TrafficLights::Inset { .. } => None,
    }
}

fn verdict(lights: TrafficLights, frames: &[ButtonFrame]) -> Result<(), String> {
    let close = frames.first().ok_or("no traffic lights")?;
    match lights {
        TrafficLights::Pinned { strip_height } => {
            let lefts: Vec<f64> = frames.iter().map(|frame| frame.left).collect();
            let want = expected(lights).map(Vec::from).unwrap_or_default();
            let top = (f64::from(strip_height) - 14.) / 2.;
            let sized = frames
                .iter()
                .all(|frame| frame.width == 14. && frame.height == 14.);
            if lefts == want && close.top == top && sized {
                Ok(())
            } else {
                Err(format!(
                    "want lefts {want:?}, top {top}, 14x14; got {frames:?}"
                ))
            }
        }
        TrafficLights::Inset { x, .. } if close.left == f64::from(x) => Ok(()),
        TrafficLights::Inset { x, .. } => Err(format!("want close left {x}; got {frames:?}")),
    }
}

fn main() -> ExitCode {
    let lights = match std::env::args().nth(1).as_deref() {
        Some("minicode") => TrafficLights::MINICODE,
        Some("minibot") => TrafficLights::MINIBOT,
        _ => {
            eprintln!("usage: traffic_lights <minicode|minibot>");
            return ExitCode::from(2);
        }
    };
    gpui_platform::application().run(move |cx| {
        let bounds = Bounds::centered(None, size(px(480.), px(240.)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: None,
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                ..WindowOptions::default()
            },
            |_, cx| cx.new(|_| Blank),
        );
        let window = match opened {
            Ok(window) => window,
            Err(error) => {
                eprintln!("traffic_lights: cannot open a window: {error:#}");
                std::process::exit(1);
            }
        };
        window
            .update(cx, |_, window, _| {
                place_traffic_lights(window, lights);
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |window, cx| {
                        let frames = traffic_light_frames(window);
                        eprintln!("traffic_lights: {frames:?}");
                        match verdict(lights, &frames) {
                            Ok(()) => cx.quit(),
                            Err(problem) => {
                                eprintln!("traffic_lights: {problem}");
                                std::process::exit(1);
                            }
                        }
                    });
                });
            })
            .ok();
        cx.activate(true);
    });
    ExitCode::SUCCESS
}
