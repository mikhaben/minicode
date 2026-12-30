use std::path::Path;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, ClipboardItem, Context, FontWeight,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ObjectFit, ParentElement, Render,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use minicode_app_client::rules::attachments::format_file_size;
use minicode_app_client::rules::blobs::Blob;
use minicode_app_client::rules::file_bytes::read_file_bytes;
use minicode_app_client::rules::file_preview::sniff_image_mime;
use minicode_connection::minicode_protocol::workspace::{FilesReadBytes, ReadPurpose};
use minicode_display::paths::display_path;
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::button::IconButton;
use minicode_ui::code_block::COPIED_FOR;
use minicode_ui::file_icon::file_type_icon;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::photos::{Decoded, decoded_image};
use minicode_ui::popover::{Anchor, Dismiss};
use minicode_ui::theme::theme;

use crate::desktop_os::DesktopOs;
use minicode_app_core::machine::Machine;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 16.;
const ZOOM_STEP: f32 = 1.5;
const FOOTER: f32 = 32.;
const IMAGE_PADDING: f32 = 16.;
const ICON: f32 = 12.;
const CARD_ICON: f32 = 20.;
const CARD_TYPE_ICON: f32 = 28.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zoom {
    Fit,
    Scale(f32),
}

impl Zoom {
    pub fn label(self) -> String {
        match self {
            Zoom::Fit => "Fit".into(),
            Zoom::Scale(scale) => format!("{}%", (scale * 100.).round()),
        }
    }

    fn base(self) -> f32 {
        match self {
            Zoom::Fit => 1.,
            Zoom::Scale(scale) => scale,
        }
    }

    pub fn zoom_in(self) -> Zoom {
        Zoom::Scale((self.base() * ZOOM_STEP).clamp(MIN_ZOOM, MAX_ZOOM))
    }

    pub fn zoom_out(self) -> Zoom {
        Zoom::Scale((self.base() / ZOOM_STEP).clamp(MIN_ZOOM, MAX_ZOOM))
    }

    pub fn toggled(self) -> Zoom {
        match self {
            Zoom::Fit => Zoom::Scale(1.),
            Zoom::Scale(_) => Zoom::Fit,
        }
    }
}

pub enum Load {
    Loading,
    Ready {
        image: Decoded,
        size: u64,
        mime: &'static str,
    },
    Unsupported {
        size: u64,
    },
    Failed(String),
}

pub struct ImageFile {
    path: String,
    cwd: String,
    local: bool,
    machine: Machine,
    load: Load,
    zoom: Zoom,
    copied: bool,
    menu: Option<gpui::Point<gpui::Pixels>>,
    checker: gpui::Entity<checker::Checker>,
    _copied: Option<Task<()>>,
    _loading: Option<Task<()>>,
    _watch: Option<super::watch::shared::Binding>,
    _release: Subscription,
}

#[cfg(test)]
#[path = "preview/watch_tests.rs"]
mod watch_tests;

#[path = "preview/checker.rs"]
mod checker;

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl ImageFile {
    pub fn new(
        path: String,
        cwd: String,
        machine: Machine,
        local: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let release = cx.on_release(|file: &mut ImageFile, cx| {
            file.release_load(cx);
        });
        let mut file = Self {
            path,
            cwd,
            local,
            machine,
            load: Load::Loading,
            zoom: Zoom::Fit,
            copied: false,
            menu: None,
            checker: cx.new(|_| checker::Checker),
            _copied: None,
            _loading: None,
            _watch: None,
            _release: release,
        };
        let mut watch = super::watch::shared::follow(&file.machine, &file.path, cx, Self::reload);
        super::watch::shared::in_window(&mut watch, window, cx);
        file._watch = Some(watch);
        file.reload(cx);
        file
    }

    pub fn load(&self) -> &Load {
        &self.load
    }

    pub fn zoom(&self) -> Zoom {
        self.zoom
    }

    pub fn set_zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        self.zoom = zoom;
        cx.notify();
    }

    pub fn copies_original(&self) -> bool {
        cfg!(target_os = "macos") && self.local
    }

    pub fn copied(&self) -> bool {
        self.copied
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub fn copy_original(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
        if !self.copies_original() {
            return;
        }
        let copy = DesktopOs::of(cx).copy_file;
        if let Err(error) = copy(Path::new(&self.path)) {
            eprintln!("Failed to copy image file: {error}");
            return;
        }
        self.copied = true;
        self._copied = Some(cx.spawn(async move |file, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = file.update(cx, |file, cx| {
                file.copied = false;
                cx.notify();
            });
        }));
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn retarget(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if path == self.path {
            return;
        }
        self.path = path;
        let mut watch = super::watch::shared::follow(&self.machine, &self.path, cx, Self::reload);
        super::watch::shared::in_window(&mut watch, window, cx);
        self._watch = Some(watch);
        self.reload(cx);
    }

    fn release_load(&mut self, cx: &mut App) {
        if let Load::Ready { image, .. } = std::mem::replace(&mut self.load, Load::Loading) {
            image.release_from_atlas(cx);
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.release_load(cx);
        cx.notify();
        let path = self.path.clone();
        self._loading = Some(cx.spawn(async move |file, cx| {
            let read = read_file_bytes(&path, ReadPurpose::Preview, None, |params| {
                file.update(cx, |file, cx| {
                    file.machine.request::<FilesReadBytes>(params, cx)
                })
                .ok()
            });
            let Some(read) = read.await else {
                return;
            };
            let load = match read {
                Err(error) => Load::Failed(error),
                Ok(bytes) => {
                    let size = bytes.len() as u64;
                    match sniff_image_mime(&bytes).or_else(|| {
                        path.to_ascii_lowercase()
                            .ends_with(".svg")
                            .then_some("image/svg+xml")
                    }) {
                        None => Load::Unsupported { size },
                        Some(mime) => {
                            let svg = cx.update(|cx| cx.svg_renderer());
                            let blob = Blob {
                                name: name_of(&path).to_owned(),
                                mime_type: mime.to_owned(),
                                size,
                                bytes,
                            };
                            match cx
                                .background_spawn(async move { decoded_image(blob, svg) })
                                .await
                            {
                                Ok(image) => Load::Ready { image, size, mime },
                                Err(error) => Load::Failed(error),
                            }
                        }
                    }
                }
            };
            let _ = file.update(cx, |file, cx| {
                if let Load::Ready { image, .. } = std::mem::replace(&mut file.load, load) {
                    image.release_from_atlas(cx);
                }
                cx.notify();
            });
        }));
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        super::watch::shared::nudge(&self.machine, Some(std::slice::from_ref(&self.path)), cx);
    }

    fn render_card(
        &self,
        icon: AnyElement,
        title: String,
        detail: String,
        retry: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let button = |id: &'static str, glyph: Option<HugeIcon>, label: &'static str| {
            div()
                .id(id)
                .named(gpui::Role::Button, label)
                .reachable(minicode_outline(theme))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .px(px(10.))
                .rounded(minicode_theme::RADIUS_DESKTOP.sm)
                .bg(theme.fill_control)
                .hover(|button| button.bg(theme.fill_strong))
                .text_step(PX_12)
                .text_color(theme.text)
                .children(glyph.map(|glyph| Icon::new(glyph, px(ICON), theme.text).stroke(1.75)))
                .child(label)
        };
        let path = self.path.clone();
        div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .max_w(px(448.))
                    .child(div().mb(px(12.)).child(icon))
                    .child(div().text_step(PX_13).text_color(theme.text).child(title))
                    .child(
                        div()
                            .mt(px(4.))
                            .text_step(PX_12)
                            .line_height(px(20.))
                            .text_color(theme.text_tertiary)
                            .child(detail),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .max_w_full()
                            .truncate()
                            .font_family(minicode_ui::font::mono_family(cx))
                            .text_step(PX_11)
                            .text_color(theme.text_faint)
                            .child(display_path(&self.path, Some(&self.cwd)).to_owned()),
                    )
                    .child(
                        div()
                            .mt(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(retry, |row| {
                                row.child(
                                    button("file-retry", Some(HugeIcon::RotateCcw), "Retry")
                                        .on_click(cx.listener(|file, _: &ClickEvent, _, cx| {
                                            file.reload(cx)
                                        })),
                                )
                            })
                            .when(self.local, |row| {
                                let path = path.clone();
                                row.child(
                                    button("file-reveal", Some(HugeIcon::Folder), "Reveal")
                                        .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                                            cx.reveal_path(Path::new(&path))
                                        }),
                                )
                            })
                            .child(button("file-copy-path", None, "Copy path").on_click(
                                move |_: &ClickEvent, _, cx: &mut App| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                                },
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_image(
        &self,
        image: &Decoded,
        size_bytes: u64,
        mime: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scaled_size = match self.zoom {
            Zoom::Fit => None,
            Zoom::Scale(scale) => Some(gpui::size(
                px(image.width * scale),
                px(image.height * scale),
            )),
        };
        let picture = div()
            .id("image-file-picture")
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "image-file-picture",
                "Image",
            ))
            .debug_selector(|| "image-file-picture".into())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size_full()
            .when_some(scaled_size, |picture, size| {
                picture.w(size.width).h(size.height)
            })
            .when(self.copies_original(), |picture| {
                picture.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|file, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        file.menu = Some(event.position);
                        cx.notify();
                    }),
                )
            })
            .child(
                minicode_ui::photos::decoded_img(image.image.clone())
                    .object_fit(ObjectFit::Contain)
                    .max_w_full()
                    .max_h_full()
                    .when(scaled_size.is_some(), |image| image.size_full()),
            );
        let mut canvas = div()
            .id("image-file-canvas")
            .debug_selector(|| "image-file-canvas".into())
            .absolute()
            .inset_0()
            .overflow_scroll()
            .cursor_pointer()
            .on_click(cx.listener(|file, _: &ClickEvent, _, cx| {
                file.set_zoom(file.zoom.toggled(), cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .min_w_full()
                    .min_h_full()
                    .p(px(IMAGE_PADDING))
                    .when_some(scaled_size, |extent, size| {
                        let gutters = px(2. * IMAGE_PADDING);
                        extent.w(size.width + gutters).h(size.height + gutters)
                    })
                    .child(picture),
            );
        canvas.style().allow_concurrent_scroll = Some(true);
        let zoom_button = |id: &'static str, glyph: HugeIcon, label: &'static str| {
            IconButton::new(id, glyph, px(ICON), label).size(minicode_ui::IconButtonSize::Small)
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        gpui::AnyView::from(self.checker.clone()).cached(
                            gpui::StyleRefinement::default()
                                .absolute()
                                .inset_0()
                                .size_full(),
                        ),
                    )
                    .child(canvas),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .h(px(FOOTER))
                    .px(px(12.))
                    .border_t_1()
                    .border_color(theme.stroke_separator)
                    .text_step(PX_11)
                    .text_color(theme.text_tertiary)
                    .child(format!(
                        "{} × {}",
                        image.width.round(),
                        image.height.round()
                    ))
                    .child(format_file_size(size_bytes))
                    .child(mime.trim_start_matches("image/").to_uppercase())
                    .child(div().flex_1())
                    .when(self.copies_original(), |footer| {
                        let (glyph, label) = if self.copied {
                            (HugeIcon::Check, "Copied")
                        } else {
                            (HugeIcon::Copy, "Copy original file")
                        };
                        footer.child(div().debug_selector(|| "image-copy-original".into()).child(
                            zoom_button("image-copy-original", glyph, label).on_click(
                                cx.listener(|file, _: &ClickEvent, _, cx| file.copy_original(cx)),
                            ),
                        ))
                    })
                    .child(
                        zoom_button("image-zoom-out", HugeIcon::Minus, "Zoom out").on_click(
                            cx.listener(|file, _: &ClickEvent, _, cx| {
                                let next = file.zoom.zoom_out();
                                file.set_zoom(next, cx)
                            }),
                        ),
                    )
                    .child(
                        div()
                            .id("image-zoom-fit")
                            .named(gpui::Role::Button, self.zoom.label())
                            .reachable(minicode_outline(theme))
                            .tooltip(minicode_ui::tooltip::tooltip("Fit to window"))
                            .w(px(44.))
                            .text_center()
                            .rounded(minicode_theme::RADIUS_DESKTOP.xs)
                            .hover(|label| label.text_color(theme.text))
                            .font_weight(FontWeight::NORMAL)
                            .on_click(cx.listener(|file, _: &ClickEvent, _, cx| {
                                file.set_zoom(Zoom::Fit, cx)
                            }))
                            .child(self.zoom.label()),
                    )
                    .child(
                        zoom_button("image-zoom-in", HugeIcon::Plus, "Zoom in").on_click(
                            cx.listener(|file, _: &ClickEvent, _, cx| {
                                let next = file.zoom.zoom_in();
                                file.set_zoom(next, cx)
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ImageFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let name = name_of(&self.path).to_owned();
        let body = match &self.load {
            Load::Loading => div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_step(PX_12)
                .text_color(theme.text_tertiary)
                .child(format!("Opening {name}…"))
                .into_any_element(),
            Load::Failed(error) => {
                let icon = Icon::new(HugeIcon::AlertCircle, px(CARD_ICON), theme.failed)
                    .into_any_element();
                let detail = error.clone();
                self.render_card(
                    icon,
                    format!("Couldn’t open {name}"),
                    detail,
                    true,
                    &theme,
                    cx,
                )
            }
            Load::Unsupported { size } => {
                let icon = file_type_icon(&name, px(CARD_TYPE_ICON));
                let detail = format!("{} · not a readable image", format_file_size(*size));
                self.render_card(icon, name.clone(), detail, false, &theme, cx)
            }
            Load::Ready { image, size, mime } => {
                let (image, size, mime) = (image.clone(), *size, *mime);
                self.render_image(&image, size, mime, &theme, cx)
            }
        };
        let menu = self.menu.map(|at| {
            let entity = cx.entity().downgrade();
            let copy = entity.clone();
            ActionMenu::new(
                "image-actions",
                Anchor::Point(at),
                "Image actions",
                move |_: Dismiss, _: &mut Window, cx: &mut App| {
                    let _ = entity.update(cx, |file, cx| {
                        file.menu = None;
                        cx.notify();
                    });
                },
            )
            .entry(MenuEntry::Item(
                MenuItem::new("Copy Original File", move |_, cx| {
                    let _ = copy.update(cx, |file, cx| file.copy_original(cx));
                })
                .icon(minicode_ui::HugeIcon::Copy),
            ))
        });
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(body)
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

    use super::*;

    const PNG: [u8; 68] = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 252, 255, 31, 0, 3, 3,
        2, 0, 239, 162, 167, 91, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    fn image(
        cx: &mut TestAppContext,
        local: bool,
    ) -> (
        Entity<ImageFile>,
        Arc<Mutex<Vec<std::path::PathBuf>>>,
        &mut VisualTestContext,
    ) {
        let copies = Arc::new(Mutex::new(Vec::new()));
        let recorded = copies.clone();
        cx.update(|cx| {
            cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
            minicode_ui::menu::bind_keys(cx);
            cx.set_global(DesktopOs {
                copy_file: Arc::new(move |path| {
                    recorded.lock().expect("copies").push(path.to_owned());
                    Ok(())
                }),
                list_editors: Arc::new(Vec::new),
                open_editor: Arc::new(|_, _| Ok(())),
            });
        });
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let (file, cx) = cx.add_window_view(move |window, cx| {
            let machines = cx.new(|_| {
                Machines::new(
                    runtime.handle().clone(),
                    minicode_app_core::client_options::client_options(),
                )
            });
            let machine = Machine {
                machines,
                id: MachineId::local(),
            };
            ImageFile::new(
                "/p/logo.png".into(),
                "/p".into(),
                machine,
                local,
                window,
                cx,
            )
        });
        cx.run_until_parked();
        file.update(cx, |file, cx| {
            let blob = Blob {
                name: "logo.png".into(),
                mime_type: "image/png".into(),
                size: PNG.len() as u64,
                bytes: PNG.to_vec(),
            };
            let decoded = decoded_image(blob, cx.svg_renderer()).expect("a 1×1 PNG");
            file._loading = None;
            file.load = Load::Ready {
                image: decoded,
                size: PNG.len() as u64,
                mime: "image/png",
            };
            cx.notify();
        });
        cx.run_until_parked();
        (file, copies, cx)
    }

    fn copied_paths(copies: &Arc<Mutex<Vec<std::path::PathBuf>>>) -> Vec<String> {
        copies
            .lock()
            .expect("copies")
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }

    fn open_large_image(
        cx: &mut TestAppContext,
        width: u32,
        height: u32,
    ) -> (Entity<ImageFile>, &mut VisualTestContext) {
        let (file, _, cx) = image(cx, false);
        file.update(cx, |file, cx| {
            let frame = image::Frame::new(image::RgbaImage::new(width, height));
            file.load = Load::Ready {
                image: Decoded::new(
                    Arc::new(gpui::RenderImage::new([frame])),
                    width as f32,
                    height as f32,
                ),
                size: 0,
                mime: "image/png",
            };
            cx.notify();
        });
        cx.simulate_resize(gpui::size(px(640.), px(480.)));
        minicode_launch::testing::render_frame(cx);
        let canvas = cx.debug_bounds("image-file-canvas").expect("image canvas");
        cx.simulate_click(canvas.center(), Modifiers::none());
        minicode_launch::testing::render_frame(cx);
        assert_eq!(file.read_with(cx, |file, _| file.zoom()), Zoom::Scale(1.));
        (file, cx)
    }

    fn pan_image(cx: &mut VisualTestContext, x: f32, y: f32) {
        let canvas = cx.debug_bounds("image-file-canvas").expect("image canvas");
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: canvas.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(x), px(y))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        minicode_launch::testing::render_frame(cx);
    }

    #[gpui::test]
    fn the_viewer_can_pan_to_every_image_edge_without_going_past_it(cx: &mut TestAppContext) {
        let (_, cx) = open_large_image(cx, 1200, 900);
        let canvas = cx.debug_bounds("image-file-canvas").expect("image canvas");
        let first = cx.debug_bounds("image-file-picture").expect("picture");
        pan_image(cx, -48., -72.);
        let diagonal = cx.debug_bounds("image-file-picture").expect("picture");
        assert_eq!(
            diagonal.origin,
            first.origin - gpui::point(px(48.), px(72.))
        );
        pan_image(cx, -3000., 0.);
        pan_image(cx, 0., -3000.);
        let last = cx.debug_bounds("image-file-picture").expect("picture");
        pan_image(cx, 3000., 0.);
        pan_image(cx, 0., 3000.);
        let returned = cx.debug_bounds("image-file-picture").expect("picture");
        assert_eq!(
            returned, first,
            "panning in reverse reaches the starting position"
        );
        assert_eq!(
            [
                first.left() - canvas.left(),
                first.top() - canvas.top(),
                canvas.right() - last.right(),
                canvas.bottom() - last.bottom(),
            ],
            [px(16.); 4],
            "each image edge is reachable with only the viewer's padding beyond it",
        );
    }

    #[gpui::test]
    fn clicking_a_letterboxed_margin_after_panning_returns_to_fit(cx: &mut TestAppContext) {
        let (file, cx) = open_large_image(cx, 1200, 260);
        let before = cx.debug_bounds("image-file-picture").expect("picture");
        pan_image(cx, -3000., 0.);
        pan_image(cx, 0., -3000.);
        let panned = cx.debug_bounds("image-file-picture").expect("picture");
        assert!(panned.left() < before.left());
        assert_eq!(panned.top(), before.top(), "the fitted axis stays centered");
        let canvas = cx.debug_bounds("image-file-canvas").expect("image canvas");
        let at = gpui::point(canvas.center().x, canvas.top() + px(8.));
        cx.simulate_click(at, Modifiers::none());
        minicode_launch::testing::render_frame(cx);
        assert_eq!(file.read_with(cx, |file, _| file.zoom()), Zoom::Fit);
        let fitted = cx
            .debug_bounds("image-file-picture")
            .expect("fitted picture");
        pan_image(cx, -3000., 0.);
        pan_image(cx, 0., -3000.);
        assert_eq!(cx.debug_bounds("image-file-picture"), Some(fitted));
    }

    #[gpui::test]
    fn copying_the_original_puts_the_file_on_the_pasteboard_and_says_copied_for_a_moment(
        cx: &mut TestAppContext,
    ) {
        let (file, copies, cx) = image(cx, true);
        let button = cx
            .debug_bounds("image-copy-original")
            .expect("the copy button on a Mac file");
        cx.simulate_click(button.center(), Modifiers::none());
        assert_eq!(copied_paths(&copies), ["/p/logo.png"]);
        assert!(file.read_with(cx, |file, _| file.copied()));
        cx.executor().advance_clock(COPIED_FOR);
        cx.run_until_parked();
        assert!(!file.read_with(cx, |file, _| file.copied()));
    }

    #[gpui::test]
    fn right_clicking_the_image_offers_copy_original_file(cx: &mut TestAppContext) {
        let (file, copies, cx) = image(cx, true);
        let picture = cx.debug_bounds("image-file-picture").expect("the picture");
        cx.simulate_mouse_down(picture.center(), MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(picture.center(), MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        assert!(file.read_with(cx, |file, _| file.menu_open()));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(copied_paths(&copies), ["/p/logo.png"]);
        assert!(!file.read_with(cx, |file, _| file.menu_open()));
    }

    #[gpui::test]
    fn a_remote_image_offers_no_copy_of_its_file(cx: &mut TestAppContext) {
        let (file, copies, cx) = image(cx, false);
        assert!(cx.debug_bounds("image-copy-original").is_none());
        file.update(cx, |file, cx| file.copy_original(cx));
        assert!(copied_paths(&copies).is_empty());
    }

    #[gpui::test]
    fn fit_and_the_failure_cards_actions_work_from_the_keyboard(cx: &mut TestAppContext) {
        use minicode_app_core::testing::keyboard::{press, tab_to};
        let (file, _, cx) = image(cx, true);
        cx.update(|window, _| window.activate_window());
        cx.simulate_a11y_activation();
        file.update(cx, |file, cx| file.set_zoom(Zoom::Scale(2.), cx));
        press(cx, "Button", "200%");
        assert!(file.read_with(cx, |file, _| file.zoom == Zoom::Fit));

        file.update(cx, |file, cx| {
            file._loading = None;
            file.load = Load::Failed("unreadable".into());
            cx.notify();
        });
        tab_to(cx, "Button", "Reveal");
        press(cx, "Button", "Copy path");
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("/p/logo.png".to_owned())
        );
        press(cx, "Button", "Retry");
        assert!(
            file.read_with(cx, |file, _| file._loading.is_some()),
            "Retry starts a fresh read"
        );
    }
}
