#[cfg(target_os = "macos")]
#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("glass-pixels: the window glass is macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    measure::run();
}

#[cfg(target_os = "macos")]
mod measure {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use gpui::{
        AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Context, Entity, IntoElement,
        ParentElement, Render, Styled, Window, WindowBounds, WindowHandle, WindowingRequest, div,
        point, px, size,
    };
    use minicode_connection::link::ConnectInfo;
    use minicode_connection::machines::Machines;
    use minicode_native::app::{APP, MainWindow, client_options, main_shell};
    use minicode_native::glass::shell_glass;
    use minicode_native::machine::Machine;
    use minicode_native::notifications::host::Effects;
    use minicode_native::offline::Shell;
    use minicode_native::settings::appearance::Preferences;
    use minicode_platform::glass::{self, Glass, offscreen};

    use super::support;

    const WIDTH: f32 = 1440.;
    const HEIGHT: f32 = 900.;
    const LOAD: Duration = Duration::from_secs(5);
    const SETTLE: Duration = Duration::from_millis(900);
    const CALIBRATION_OPACITY: f64 = 0.15;

    struct Counted {
        root: Option<Entity<Shell>>,
        renders: Rc<Cell<u64>>,
    }

    impl Render for Counted {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let frame = div().size_full();
            match &self.root {
                Some(root) => frame.child(root.clone()),
                None => frame,
            }
        }
    }

    #[derive(Clone, Copy)]
    struct Region {
        name: &'static str,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
    }

    const WORKSPACE: [Region; 3] = [
        Region {
            name: "rail",
            left: 12.,
            top: 520.,
            right: 188.,
            bottom: 860.,
        },
        Region {
            name: "sessions",
            left: 372.,
            top: 700.,
            right: 404.,
            bottom: 898.,
        },
        Region {
            name: "main",
            left: 468.,
            top: 180.,
            right: 505.,
            bottom: 640.,
        },
    ];

    const SETTINGS: [Region; 2] = [
        Region {
            name: "settings-nav",
            left: 8.,
            top: 600.,
            right: 192.,
            bottom: 880.,
        },
        Region {
            name: "settings-page",
            left: 212.,
            top: 60.,
            right: 1430.,
            bottom: 90.,
        },
    ];

    struct Calibration {
        tint: [f64; 3],
        backdrop: [f64; 3],
    }

    impl Calibration {
        fn opacity(&self, pixel: [u8; 4]) -> f64 {
            if pixel[3] < 255 {
                return f64::from(pixel[3]) / 255.;
            }
            let mut weighted = 0.;
            let mut weights = 0.;
            for ((tint, backdrop), value) in self.tint.iter().zip(self.backdrop).zip(pixel) {
                let span = tint - backdrop;
                let shown = f64::from(value) - backdrop;
                weighted += shown * span.signum();
                weights += span.abs();
            }
            weighted / weights
        }
    }

    fn dominant(image: &image::RgbaImage, region: Region, scale: f32) -> ([u8; 4], f64) {
        let mut counts: HashMap<[u8; 4], u32> = HashMap::new();
        let mut total = 0;
        let x = (region.left * scale) as u32..(region.right * scale) as u32;
        for y in (region.top * scale) as u32..(region.bottom * scale) as u32 {
            for x in x.clone() {
                *counts.entry(image.get_pixel(x, y).0).or_default() += 1;
                total += 1;
            }
        }
        let (pixel, count) = counts
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .expect("a region holds pixels");
        (pixel, f64::from(count) / f64::from(total))
    }

    fn fail(problem: impl std::fmt::Display) -> ! {
        eprintln!("glass-pixels: {problem}");
        std::process::exit(1);
    }

    fn captured(
        window: AnyWindowHandle,
        out: &Path,
        tag: &str,
        cx: &mut AsyncApp,
    ) -> image::RgbaImage {
        let png = window
            .update(cx, |_, window, _| offscreen::capture(window))
            .unwrap_or_else(|error| fail(error))
            .unwrap_or_else(|error| fail(error));
        std::fs::write(out.join(format!("{tag}.png")), &png).unwrap_or_else(|error| fail(error));
        image::load_from_memory(&png)
            .unwrap_or_else(|error| fail(error))
            .to_rgba8()
    }

    fn channels(pixel: [u8; 4]) -> [f64; 3] {
        [pixel[0], pixel[1], pixel[2]].map(f64::from)
    }

    fn options(cx: &App) -> gpui::WindowOptions {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(WIDTH), px(HEIGHT)));
        gpui::WindowOptions {
            show: false,
            focus: false,
            ..minicode_launch::window_options(
                APP.title,
                true,
                APP.app_owns_titlebar_drag,
                Some(WindowBounds::Windowed(bounds)),
                cx,
            )
        }
    }

    fn parked(window: AnyWindowHandle, cx: &mut App) {
        window
            .update(cx, |_, window, _| offscreen::park(window))
            .unwrap_or_else(|error| fail(error))
            .unwrap_or_else(|error| fail(error));
    }

    fn set_prefs(sidebar_opacity: f32, body_glass: bool, cx: &mut App) {
        let mut prefs = cx.global::<Preferences>().clone();
        prefs.sidebar_opacity = sidebar_opacity;
        prefs.body_glass = body_glass;
        prefs.apply(cx);
    }

    pub fn run() {
        let out = PathBuf::from(
            std::env::args()
                .nth(1)
                .unwrap_or_else(|| fail("usage: glass_pixels <out dir>")),
        );
        std::fs::create_dir_all(&out).unwrap_or_else(|error| fail(error));
        let runtime = minicode_connection::runtime().unwrap_or_else(|error| fail(error));
        let server = support::serve("demo");
        let data = tempfile::tempdir().unwrap_or_else(|error| fail(error));
        let data_root = data.path().to_owned();
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let handle = runtime.handle().clone();
        gpui_platform::application()
            .with_windowing(WindowingRequest::Headless)
            .with_assets(minicode_ui::IconAssets)
            .run(move |cx| {
                minicode_native::settings::runtime::init(&data_root, cx);
                let calibration_renders = Rc::new(Cell::new(0));
                let calibration: WindowHandle<Counted> = cx
                    .open_window(options(cx), |_, cx| {
                        cx.new(|_| Counted {
                            root: None,
                            renders: calibration_renders,
                        })
                    })
                    .unwrap_or_else(|error| fail(error));
                parked(calibration.into(), cx);
                let renders = Rc::new(Cell::new(0));
                let counter = renders.clone();
                let main: WindowHandle<Counted> = cx
                    .open_window(options(cx), move |window, cx| {
                        let machines = cx.new(|_| Machines::new(handle, client_options()));
                        let machine = Machine::local(machines, source, cx);
                        let shell = cx.new(|cx| {
                            main_shell(
                                MainWindow {
                                    machine: Some(machine),
                                    data_root,
                                    screenshot: None,
                                    drive: None,
                                    glass: true,
                                    global_hotkey: false,
                                    notifications: Effects::silent(),
                                },
                                window,
                                cx,
                            )
                        });
                        cx.new(|_| Counted {
                            root: Some(shell),
                            renders: counter,
                        })
                    })
                    .unwrap_or_else(|error| fail(error));
                parked(main.into(), cx);
                let prefs = cx.global::<Preferences>().clone();
                prefs.apply(cx);
                cx.spawn(async move |cx| {
                    let _keep = (server, data, runtime);
                    phases(calibration, main, renders, &out, cx).await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
    }

    async fn phases(
        calibration: WindowHandle<Counted>,
        main: WindowHandle<Counted>,
        renders: Rc<Cell<u64>>,
        out: &Path,
        cx: &mut AsyncApp,
    ) {
        cx.background_executor().timer(LOAD).await;
        let tint = cx.update(|cx| shell_glass(minicode_ui::theme(cx), 1.).tint);
        let calibrate = |opacity: f64, cx: &mut AsyncApp| {
            calibration
                .update(cx, |_, window, _| {
                    glass::enable(
                        window,
                        Glass {
                            tint,
                            opacity,
                            blur: 24,
                        },
                    )
                })
                .unwrap_or_else(|error| fail(error));
        };
        calibrate(1., cx);
        cx.background_executor().timer(SETTLE).await;
        let scale = 2.;
        let center = Region {
            name: "calibration",
            left: 400.,
            top: 300.,
            right: 1000.,
            bottom: 600.,
        };
        let full = dominant(
            &captured(calibration.into(), out, "calibration-opaque", cx),
            center,
            scale,
        )
        .0;
        calibrate(CALIBRATION_OPACITY, cx);
        cx.background_executor().timer(SETTLE).await;
        let partial = dominant(
            &captured(calibration.into(), out, "calibration-partial", cx),
            center,
            scale,
        )
        .0;
        let tint_channels = channels(full);
        let partial = channels(partial);
        let backdrop = [0, 1, 2].map(|channel| {
            (partial[channel] - CALIBRATION_OPACITY * tint_channels[channel])
                / (1. - CALIBRATION_OPACITY)
        });
        let calibration_fit = Calibration {
            tint: tint_channels,
            backdrop,
        };
        eprintln!(
            "calibration tint {:?} expected {:?} backdrop {:?}",
            full,
            [tint.r, tint.g, tint.b].map(|channel| (channel * 255.).round() as u8),
            backdrop.map(|channel| channel.round())
        );
        let _ = calibration.update(cx, |_, window, _| window.remove_window());
        let phases: [(&str, f32, bool); 4] = [
            ("15", 0.15, true),
            ("45", 0.45, true),
            ("100", 1., true),
            ("45-main-opaque", 0.45, false),
        ];
        for (page, regions) in [("workspace", &WORKSPACE[..]), ("settings", &SETTINGS[..])] {
            if page == "settings" {
                main.update(cx, |root, window, cx| {
                    if let Some(shell) = &root.root {
                        let workspace = shell.read(cx).workspace.clone();
                        workspace.update(cx, |workspace, cx| {
                            workspace.open_settings_page("appearance", window, cx)
                        });
                    }
                })
                .unwrap_or_else(|error| fail(error));
                cx.background_executor().timer(SETTLE).await;
            }
            for (tag, sidebar_opacity, body_glass) in phases {
                let before = renders.get();
                cx.update(|cx| set_prefs(sidebar_opacity, body_glass, cx));
                cx.background_executor().timer(SETTLE).await;
                let drawn = renders.get() - before;
                let image = captured(main.into(), out, &format!("{page}-{tag}"), cx);
                let measured: Vec<String> = regions
                    .iter()
                    .map(|region| {
                        let (pixel, share) = dominant(&image, *region, scale);
                        format!(
                            "{} {:.3} (rgba {:?}, {:.0}% of the region)",
                            region.name,
                            calibration_fit.opacity(pixel),
                            pixel,
                            share * 100.
                        )
                    })
                    .collect();
                eprintln!(
                    "{page} sidebar {:.0}% main glass {}: renders {drawn}; {}",
                    sidebar_opacity * 100.,
                    if body_glass { "on" } else { "off" },
                    measured.join("; ")
                );
            }
        }
    }
}
