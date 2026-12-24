use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Bounds, Pixels, Rgba, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::http::{Request, Response};
use wry::{NewWindowResponse, Rect, WebView, WebViewBuilder};

use super::sanitize::{PREVIEW_SCHEME, PREVIEW_URL, STATIC_HTML_CSP, allows_navigation, served};

pub type DocumentCell = Rc<RefCell<Option<String>>>;

pub struct StaticWebView {
    view: WebView,
    last_bounds: Option<Bounds<Pixels>>,
    visible: bool,
}

fn channel(value: f32) -> u8 {
    (value.clamp(0., 1.) * 255.).round() as u8
}

fn not_found() -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(404)
        .body(Cow::Borrowed(&[][..]))
        .unwrap_or_default()
}

pub fn respond_document(
    document: &DocumentCell,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    if !served(request.method().as_str(), request.uri().path()) {
        return not_found();
    }
    let Some(html) = document.borrow().clone() else {
        return not_found();
    };
    Response::builder()
        .status(200)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Content-Security-Policy", STATIC_HTML_CSP)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Cow::Owned(html.into_bytes()))
        .unwrap_or_else(|_| not_found())
}

fn rect_for(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        position: LogicalPosition::new(
            f64::from(f32::from(bounds.left())),
            f64::from(f32::from(bounds.top())),
        )
        .into(),
        size: LogicalSize::new(
            f64::from(f32::from(bounds.size.width).max(0.)),
            f64::from(f32::from(bounds.size.height).max(0.)),
        )
        .into(),
    }
}

pub fn can_embed(window: &Window) -> bool {
    matches!(
        HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()),
        Ok(RawWindowHandle::AppKit(_))
    )
}

impl StaticWebView {
    pub fn new(
        window: &Window,
        document: DocumentCell,
        bounds: Bounds<Pixels>,
        background: Rgba,
    ) -> Result<Self, String> {
        let view = WebViewBuilder::new()
            .with_custom_protocol(PREVIEW_SCHEME.to_owned(), move |_, request| {
                respond_document(&document, &request)
            })
            .with_javascript_disabled()
            .with_navigation_handler(|url| allows_navigation(&url))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_clipboard(false)
            .with_focused(false)
            .with_autoplay(false)
            .with_background_color((
                channel(background.r),
                channel(background.g),
                channel(background.b),
                255,
            ))
            .with_visible(false)
            .with_devtools(false)
            .with_incognito(true)
            .with_url(PREVIEW_URL)
            .with_bounds(rect_for(bounds))
            .build_as_child(window)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            view,
            last_bounds: Some(bounds),
            visible: false,
        })
    }

    pub fn reload(&self) {
        let _reloaded = self.view.load_url(PREVIEW_URL);
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            let _changed = self.view.set_visible(visible);
            self.visible = visible;
        }
    }

    pub fn sync_bounds(&mut self, bounds: Bounds<Pixels>, show: bool) {
        if bounds.size.width <= gpui::px(0.) || bounds.size.height <= gpui::px(0.) || !show {
            self.set_visible(false);
            return;
        }
        if self.last_bounds != Some(bounds) {
            let _moved = self.view.set_bounds(rect_for(bounds));
            self.last_bounds = Some(bounds);
        }
        self.set_visible(true);
    }
}

impl Drop for StaticWebView {
    fn drop(&mut self) {
        let _hidden = self.view.set_visible(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(method: &str, path: &str) -> Request<Vec<u8>> {
        Request::builder()
            .method(method)
            .uri(format!("{PREVIEW_SCHEME}://localhost{path}"))
            .body(Vec::new())
            .expect("request")
    }

    #[test]
    fn document_protocol_serves_only_static_csp_document_and_denies_other_paths() {
        let doc: DocumentCell = Rc::new(RefCell::new(Some("<h1>Safe</h1>".into())));
        let ok = respond_document(&doc, &get("GET", "/document"));
        assert_eq!(ok.status(), 200);
        assert_eq!(
            ok.headers()
                .get("Content-Security-Policy")
                .and_then(|v| v.to_str().ok()),
            Some(STATIC_HTML_CSP)
        );
        assert_eq!(
            ok.headers()
                .get("X-Content-Type-Options")
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        assert_eq!(ok.body().as_ref(), b"<h1>Safe</h1>");
        assert_eq!(
            respond_document(&doc, &get("GET", "/etc/passwd")).status(),
            404
        );
        assert_eq!(
            respond_document(&doc, &get("POST", "/document")).status(),
            404
        );
    }
}
