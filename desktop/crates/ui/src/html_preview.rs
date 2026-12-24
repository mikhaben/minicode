use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement, Render, Rgba, Styled, Subscription,
    Window, canvas, div, prelude::*, px,
};

use crate::theme::theme;
use crate::type_scale::{PX_12, PX_13, TypeScaled};

pub mod sanitize;
#[cfg(target_os = "macos")]
pub mod webview;

use sanitize::{extract_static_text, sanitize_static_html};

fn channel(value: f32) -> u8 {
    (value.clamp(0., 1.) * 255.).round() as u8
}

fn base_css(background: Rgba, foreground: Rgba, dark: bool) -> String {
    let scheme = if dark { "dark" } else { "light" };
    format!(
        ":root{{color-scheme:{scheme};}}html,body{{background:rgb({} {} {});color:rgb({} {} {});font-family:system-ui,-apple-system,BlinkMacSystemFont,\"Segoe UI\",sans-serif;line-height:1.5;}}body{{margin:16px;}}",
        channel(background.r),
        channel(background.g),
        channel(background.b),
        channel(foreground.r),
        channel(foreground.g),
        channel(foreground.b),
    )
}

pub struct HtmlPreview {
    raw: String,
    sanitized: Result<String, String>,
    fallback_text: String,
    visible: bool,
    #[cfg(target_os = "macos")]
    document: webview::DocumentCell,
    #[cfg(target_os = "macos")]
    host: Rc<RefCell<Option<Result<webview::StaticWebView, String>>>>,
    _release: Subscription,
}

impl HtmlPreview {
    pub fn new(raw: String, cx: &mut Context<Self>) -> Self {
        let (bg, fg, dark) = Self::palette(cx);
        let sanitized = sanitize_static_html(&raw, &base_css(bg, fg, dark));
        let fallback_text = sanitized
            .as_deref()
            .map(extract_static_text)
            .unwrap_or_default();
        #[cfg(target_os = "macos")]
        let document: webview::DocumentCell = Rc::new(RefCell::new(sanitized.clone().ok()));
        #[cfg(target_os = "macos")]
        let host: Rc<RefCell<Option<Result<webview::StaticWebView, String>>>> =
            Rc::new(RefCell::new(None));
        #[cfg(target_os = "macos")]
        let released = host.clone();
        let release = cx.on_release(move |_: &mut HtmlPreview, _| {
            #[cfg(target_os = "macos")]
            {
                released.borrow_mut().take();
            }
        });
        Self {
            raw,
            sanitized,
            fallback_text,
            visible: true,
            #[cfg(target_os = "macos")]
            document,
            #[cfg(target_os = "macos")]
            host,
            _release: release,
        }
    }

    fn palette(cx: &App) -> (Rgba, Rgba, bool) {
        let t = theme(cx);
        let bg = t.bg.to_rgb();
        let fg = t.text.to_rgb();
        let luma = 0.2126 * bg.r + 0.7152 * bg.g + 0.0722 * bg.b;
        (bg, fg, luma < 0.5)
    }

    pub fn set_html(&mut self, raw: String, cx: &mut Context<Self>) {
        if self.raw == raw {
            return;
        }
        self.raw = raw;
        let (bg, fg, dark) = Self::palette(cx);
        self.sanitized = sanitize_static_html(&self.raw, &base_css(bg, fg, dark));
        self.fallback_text = self
            .sanitized
            .as_deref()
            .map(extract_static_text)
            .unwrap_or_default();
        #[cfg(target_os = "macos")]
        {
            *self.document.borrow_mut() = self.sanitized.clone().ok();
            if let Some(Ok(view)) = self.host.borrow_mut().as_mut() {
                if self.sanitized.is_ok() {
                    view.reload();
                } else {
                    view.set_visible(false);
                }
            }
        }
        cx.notify();
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        #[cfg(target_os = "macos")]
        if !visible && let Some(Ok(view)) = self.host.borrow_mut().as_mut() {
            view.set_visible(false);
        }
        cx.notify();
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn sanitized(&self) -> Result<&str, &str> {
        self.sanitized.as_deref().map_err(String::as_str)
    }

    fn render_fallback(&self, cx: &App, note: &'static str) -> AnyElement {
        let t = *theme(cx);
        let text = if self.fallback_text.is_empty() {
            "Empty HTML document".to_owned()
        } else {
            self.fallback_text.clone()
        };
        div()
            .id("html-preview-fallback")
            .debug_selector(|| "html-preview-fallback".to_owned())
            .size_full()
            .overflow_y_scroll()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_step(PX_12).text_color(t.text_faint).child(note))
            .child(
                div()
                    .text_step(PX_13)
                    .line_height(px(22.))
                    .text_color(t.text_secondary)
                    .child(text),
            )
            .into_any_element()
    }
}

impl Render for HtmlPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *theme(cx);
        if let Err(error) = &self.sanitized {
            return div()
                .id("html-preview-error")
                .debug_selector(|| "html-preview-error".to_owned())
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .text_step(PX_12)
                .text_color(t.text_tertiary)
                .child(error.clone())
                .into_any_element();
        }
        #[cfg(target_os = "macos")]
        {
            if !webview::can_embed(window) {
                return self.render_fallback(
                    cx,
                    "Static HTML preview (scripts and external resources disabled)",
                );
            }
            let host = self.host.clone();
            let document = self.document.clone();
            let visible = self.visible;
            let background = t.bg.to_rgb();
            let failed = self
                .host
                .borrow()
                .as_ref()
                .and_then(|res| res.as_ref().err().cloned());
            if let Some(error) = failed {
                return div()
                    .id("html-preview-error")
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(24.))
                    .text_step(PX_12)
                    .text_color(t.text_tertiary)
                    .child(format!("Couldn’t show HTML preview: {error}"))
                    .into_any_element();
            }
            if !visible {
                if let Some(Ok(view)) = host.borrow_mut().as_mut() {
                    view.set_visible(false);
                }
                return self
                    .render_fallback(cx, "Static HTML preview (paused while an overlay is open)");
            }
            div()
                .id("html-preview")
                .debug_selector(|| "html-preview".to_owned())
                .size_full()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let clipped = bounds.intersect(&window.content_mask().bounds);
                            let mut slot = host.borrow_mut();
                            if slot.is_none() && visible {
                                *slot = Some(webview::StaticWebView::new(
                                    window,
                                    document.clone(),
                                    clipped,
                                    background,
                                ));
                            }
                            if let Some(Ok(view)) = slot.as_mut() {
                                view.sync_bounds(clipped, visible);
                            }
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = window;
            self.render_fallback(
                cx,
                "Static HTML preview (interactive web preview is available on macOS; switch to Source to edit)",
            )
        }
    }
}
