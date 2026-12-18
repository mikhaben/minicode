use std::process::ExitCode;

use gpui::{
    AppContext, Bounds, Context, IntoElement, ParentElement, Render, Rgba, Styled, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, px, size,
};
use minicode_platform::glass::{self, BLUR_DEFAULT, Glass};
use minicode_platform::{TrafficLights, place_traffic_lights};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSUserInterfaceItemIdentification, NSView};
#[cfg(target_os = "macos")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

struct Shell {
    sidebar: gpui::Hsla,
    pane: gpui::Hsla,
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .child(div().w(px(220.)).h_full().bg(self.sidebar))
            .child(div().flex_1().h_full().bg(self.pane))
    }
}

#[derive(Debug)]
struct State {
    opaque: bool,
    tint_alpha: f64,
    backing_visible: bool,
    number: isize,
}

#[cfg(not(target_os = "macos"))]
fn state(_: &Window) -> Option<State> {
    None
}

#[cfg(target_os = "macos")]
#[allow(
    unsafe_code,
    reason = "the example reads AppKit state through GPUI's live content view"
)]
fn state(window: &Window) -> Option<State> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    let view = unsafe { &*appkit.ns_view.as_ptr().cast::<NSView>() };
    let ns_window = view.window()?;
    let content = ns_window.contentView()?;
    let backing_visible = content.subviews().iter().any(|subview| {
        subview
            .identifier()
            .is_some_and(|id| id.to_string() == "minicode.glass-backing")
            && !subview.isHidden()
    });
    Some(State {
        opaque: ns_window.isOpaque(),
        tint_alpha: ns_window.backgroundColor().alphaComponent(),
        backing_visible,
        number: ns_window.windowNumber(),
    })
}

fn fail(problem: String) -> ! {
    eprintln!("glass: {problem}");
    std::process::exit(1);
}

fn main() -> ExitCode {
    let out = std::env::args().nth(1);
    gpui_platform::application().run(move |cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let tint: Rgba = theme.bg.into();
        let bounds = Bounds::centered(None, size(px(640.), px(400.)), cx);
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
            |_, cx| {
                cx.new(|_| Shell {
                    sidebar: theme.bg.opacity(0.),
                    pane: theme.bg,
                })
            },
        );
        let Ok(window) = opened else {
            fail("cannot open a window".into());
        };
        window
            .update(cx, |_, window, _| {
                place_traffic_lights(window, TrafficLights::MINICODE);
                glass::enable(
                    window,
                    Glass {
                        tint,
                        opacity: 0.6,
                        blur: BLUR_DEFAULT,
                    },
                );
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |window, cx| {
                        let on = state(window).unwrap_or_else(|| fail("no NSWindow".into()));
                        eprintln!("glass on: {on:?}");
                        if on.opaque || (on.tint_alpha - 0.6).abs() > 0.001 || !on.backing_visible {
                            fail(format!("glass did not take: {on:?}"));
                        }
                        if let Some(out) = &out {
                            let status = std::process::Command::new("screencapture")
                                .args(["-x", "-o", "-l", &on.number.to_string(), out])
                                .status();
                            eprintln!("glass: screencapture {status:?}");
                        }
                        glass::disable(window, tint);
                        let off = state(window).unwrap_or_else(|| fail("no NSWindow".into()));
                        eprintln!("glass off: {off:?}");
                        if !off.opaque || (off.tint_alpha - 1.).abs() > 0.001 || off.backing_visible
                        {
                            fail(format!("glass did not turn off: {off:?}"));
                        }
                        cx.quit();
                    });
                });
            })
            .ok();
        cx.activate(true);
    });
    ExitCode::SUCCESS
}
