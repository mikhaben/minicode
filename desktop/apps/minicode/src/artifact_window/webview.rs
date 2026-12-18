use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use gpui::{Pixels, Rgba, Size, Window};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::http::{Request, Response};
use wry::{NewWindowResponse, Rect, WebView, WebViewBuilder};

use super::page::{HTML_CSP, HTML_SCHEME, PAGE_URL, allows_navigation, link_to_open, served};

pub type Page = Rc<RefCell<Option<String>>>;

pub struct PageView(WebView);

pub(crate) fn rect(size: Size<Pixels>) -> Rect {
    Rect {
        position: LogicalPosition::new(0., 0.).into(),
        size: LogicalSize::new(
            f64::from(f32::from(size.width)),
            f64::from(f32::from(size.height)),
        )
        .into(),
    }
}

pub(crate) fn not_found() -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(404)
        .body(Cow::Borrowed(&[][..]))
        .unwrap_or_default()
}

fn respond(page: &Page, request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    if !served(request.method().as_str(), request.uri().path()) {
        return not_found();
    }
    let Some(html) = page.borrow().clone() else {
        return not_found();
    };
    Response::builder()
        .status(200)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Content-Security-Policy", HTML_CSP)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Cow::Owned(html.into_bytes()))
        .unwrap_or_else(|_| not_found())
}

pub(crate) fn channel(value: f32) -> u8 {
    (value.clamp(0., 1.) * 255.).round() as u8
}

impl PageView {
    pub fn new(
        window: &Window,
        page: Page,
        links: UnboundedSender<String>,
        background: Rgba,
    ) -> Result<PageView, String> {
        WebViewBuilder::new()
            .with_custom_protocol(HTML_SCHEME.to_owned(), move |_, request| {
                respond(&page, &request)
            })
            .with_ipc_handler(move |request| {
                if let Some(url) = link_to_open(request.body()) {
                    let _closed = links.unbounded_send(url);
                }
            })
            .with_navigation_handler(|url| allows_navigation(&url))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_background_color((
                channel(background.r),
                channel(background.g),
                channel(background.b),
                255,
            ))
            .with_visible(false)
            .with_devtools(false)
            .with_incognito(true)
            .with_bounds(rect(window.viewport_size()))
            .build_as_child(window)
            .map(PageView)
            .map_err(|error| error.to_string())
    }

    pub fn load(&self) -> Result<(), String> {
        self.0.load_url(PAGE_URL).map_err(|error| error.to_string())
    }

    pub fn show(&self, visible: bool) {
        let _hidden = self.0.set_visible(visible);
    }

    pub fn fit(&self, size: Size<Pixels>) {
        let _kept = self.0.set_bounds(rect(size));
    }

    pub fn run(&self, script: &str) {
        let _gone = self.0.evaluate_script(script);
    }
}
