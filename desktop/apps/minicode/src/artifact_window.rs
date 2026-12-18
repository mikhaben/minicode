mod page;
pub(crate) mod webview;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, AppContext, Bounds, Context, Global, IntoElement, ParentElement, Pixels, Render,
    SharedString, Size, Styled, Subscription, Task, TitlebarOptions, Window, WindowBounds,
    WindowHandle, WindowOptions, div, prelude::*, px, size,
};
use minicode_app_client::rules::workspace_tabs::ArtifactTabSource;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::ErrorCode;
use minicode_connection::minicode_protocol::artifacts::{
    Artifact, ArtifactIdParams, ArtifactKind, ArtifactsGet,
};
use minicode_theme::Theme;
use minicode_ui::theme::theme;

use crate::artifacts::{UNSUPPORTED, artifact_label, gone, on_each_revision, read_failed};
use crate::machine::Machine;
use minicode_ui::type_scale::{PX_13, TextStep, TypeScaled};
use page::{framed_page, theme_script, too_long};
use webview::{Page, PageView};

const WINDOW_WIDTH: f32 = 1024.;
const WINDOW_HEIGHT: f32 = 768.;
const STATE_TEXT: TextStep = PX_13;
const STATE_PAD: f32 = 24.;

type Key = (Option<String>, String);

#[derive(Default)]
struct ArtifactWindows(HashMap<Key, WindowHandle<ArtifactWindow>>);

impl Global for ArtifactWindows {}

pub fn open_artifact_window(
    source: &ArtifactTabSource,
    machine: Machine,
    cx: &mut App,
) -> Result<(), String> {
    let key = (source.env.clone(), source.id.clone());
    if let Some(handle) = cx.default_global::<ArtifactWindows>().0.get(&key).copied()
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return Ok(());
    }
    let title = Some(source.title.trim())
        .filter(|title| !title.is_empty())
        .unwrap_or(artifact_label(source.kind))
        .to_owned();
    let bounds = Bounds::centered(None, size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), cx);
    let id = source.id.clone();
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from(title)),
                    ..TitlebarOptions::default()
                }),
                focus: true,
                show: true,
                ..WindowOptions::default()
            },
            move |window, cx| cx.new(|cx| ArtifactWindow::new(id, machine, window, cx)),
        )
        .map_err(|error| error.to_string())?;
    cx.default_global::<ArtifactWindows>().0.insert(key, handle);
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Loading,
    Page,
    Message { text: String, alert: bool },
}

pub fn shown_after(read: &Result<Artifact, CommandError>, had_page: bool) -> Result<String, Shown> {
    let noun = artifact_label(ArtifactKind::Html).to_lowercase();
    match read {
        Ok(artifact) if artifact.summary.kind != ArtifactKind::Html => Err(Shown::Message {
            text: UNSUPPORTED.to_owned(),
            alert: false,
        }),
        Ok(artifact) => match too_long(artifact.body.chars().count()) {
            Some(text) => Err(Shown::Message { text, alert: true }),
            None => Ok(artifact.body.clone()),
        },
        Err(CommandError::Server(wire)) if wire.code == ErrorCode::NotFound => {
            Err(Shown::Message {
                text: gone(&noun),
                alert: false,
            })
        }
        Err(_) if had_page => Err(Shown::Page),
        Err(error) => Err(Shown::Message {
            text: read_failed(&noun, &error.to_string()),
            alert: true,
        }),
    }
}

pub type VisualOpen = Rc<dyn Fn(&Path, &mut App)>;

pub struct VisualOpener(pub VisualOpen);

impl Global for VisualOpener {}

pub fn visual_file(data_root: &Path, id: &str) -> Result<PathBuf, String> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "The visual id {id:?} cannot name a file: only letters, digits, - and _ can"
        ));
    }
    Ok(data_root.join("visuals").join(format!("{id}.html")))
}

fn browser_body(read: Result<Artifact, CommandError>) -> Result<String, String> {
    let noun = artifact_label(ArtifactKind::Html).to_lowercase();
    match read {
        Ok(artifact) if artifact.summary.kind != ArtifactKind::Html => Err(UNSUPPORTED.to_owned()),
        Ok(artifact) => Ok(artifact.body),
        Err(CommandError::Server(wire)) if wire.code == ErrorCode::NotFound => Err(gone(&noun)),
        Err(error) => Err(read_failed(&noun, &error.to_string())),
    }
}

pub fn open_in_browser(
    source: &ArtifactTabSource,
    machine: Machine,
    data_root: &Path,
    cx: &mut App,
) -> Task<Result<PathBuf, String>> {
    let path = match visual_file(data_root, &source.id) {
        Ok(path) => path,
        Err(problem) => return Task::ready(Err(problem)),
    };
    let read = machine.request::<ArtifactsGet>(
        ArtifactIdParams {
            id: source.id.clone(),
            app: None,
        },
        cx,
    );
    cx.spawn(async move |cx| {
        let body = browser_body(read.await)?;
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, body))
            .map_err(|error| format!("Writing the visual to {} failed: {error}", path.display()))?;
        cx.update(|cx| match cx.try_global::<VisualOpener>() {
            Some(opener) => {
                let opener = opener.0.clone();
                opener(&path, cx)
            }
            None => cx.open_with_system(&path),
        });
        Ok(path)
    })
}

pub struct ArtifactWindow {
    id: String,
    machine: Machine,
    shown: Shown,
    body: Option<String>,
    page: Page,
    view: Option<PageView>,
    fitted: Option<Size<Pixels>>,
    latest: u64,
    _follow: Task<()>,
    _links: Task<()>,
    _theme: Subscription,
}

impl ArtifactWindow {
    fn new(id: String, machine: Machine, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let page: Page = Rc::new(RefCell::new(None));
        let (links, mut clicked) = mpsc::unbounded::<String>();
        let background = theme(cx).bg.to_rgb();
        let (view, shown) = match PageView::new(window, page.clone(), links, background) {
            Ok(view) => (Some(view), Shown::Loading),
            Err(text) => (None, Shown::Message { text, alert: true }),
        };
        let opened = cx.spawn(async move |_, cx| {
            while let Some(url) = clicked.next().await {
                cx.update(|cx| cx.open_url(&url));
            }
        });
        let follow = on_each_revision(&machine, cx, Self::read);
        let themed = cx.observe_global::<Theme>(|window, cx| {
            if let Some(view) = &window.view {
                view.run(&theme_script(theme(cx)));
            }
            window.reframe(cx);
        });
        Self {
            id,
            machine,
            shown,
            body: None,
            page,
            view,
            fitted: None,
            latest: 0,
            _follow: follow,
            _links: opened,
            _theme: themed,
        }
    }

    fn reframe(&mut self, cx: &App) {
        let framed = self
            .body
            .as_deref()
            .map(|body| framed_page(body, theme(cx)));
        *self.page.borrow_mut() = framed;
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.latest += 1;
        let request = self.latest;
        let read = self.machine.request::<ArtifactsGet>(
            ArtifactIdParams {
                id: self.id.clone(),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |window, cx| {
            let read = read.await;
            let _closed = window.update(cx, |window, cx| {
                if request == window.latest {
                    window.answer(read, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn answer(&mut self, read: Result<Artifact, CommandError>, cx: &mut Context<Self>) {
        if self.view.is_none() {
            return;
        }
        match shown_after(&read, self.body.is_some()) {
            Ok(body) => {
                let changed = self.body.as_deref() != Some(body.as_str());
                self.body = Some(body);
                self.shown = Shown::Page;
                if changed {
                    self.reframe(cx);
                    if let Some(view) = &self.view
                        && let Err(text) = view.load()
                    {
                        self.shown = Shown::Message { text, alert: true };
                    }
                }
            }
            Err(Shown::Page) => {}
            Err(shown) => {
                self.body = None;
                self.reframe(cx);
                self.shown = shown;
            }
        }
        if let Some(view) = &self.view {
            view.show(self.shown == Shown::Page);
        }
    }
}

impl Render for ArtifactWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        if self.fitted != Some(viewport)
            && let Some(view) = &self.view
        {
            view.fit(viewport);
            self.fitted = Some(viewport);
        }
        let theme = *theme(cx);
        let selector = format!("artifact-window-{}", self.id);
        div()
            .root_type()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(STATE_PAD))
            .bg(theme.bg)
            .text_center()
            .text_step(STATE_TEXT)
            .text_color(theme.text_tertiary)
            .children(match &self.shown {
                Shown::Message { text, alert } => Some(
                    div()
                        .id("artifact-window-state")
                        .debug_selector(|| "artifact-window-state".to_owned())
                        .role(if *alert {
                            gpui::Role::Alert
                        } else {
                            gpui::Role::Status
                        })
                        .child(text.clone()),
                ),
                Shown::Loading | Shown::Page => None,
            })
    }
}

#[cfg(test)]
mod tests {
    use minicode_connection::minicode_protocol::WireError;

    use super::*;

    fn artifact(kind: &str, body: &str) -> Artifact {
        serde_json::from_value(serde_json::json!({
            "id": "a1", "kind": kind, "title": "Chart", "sessionId": "s-1",
            "createdAt": 0, "updatedAt": 0, "body": body
        }))
        .expect("an artifact")
    }

    fn failed(code: ErrorCode) -> Result<Artifact, CommandError> {
        Err(CommandError::Server(WireError::new(code, "offline")))
    }

    #[test]
    fn a_visual_shows_its_page_and_a_later_failure_keeps_it() {
        assert_eq!(
            shown_after(&Ok(artifact("html", "<p>chart</p>")), false),
            Ok("<p>chart</p>".to_owned())
        );
        assert_eq!(
            shown_after(&failed(ErrorCode::Internal), true),
            Err(Shown::Page)
        );
    }

    #[test]
    fn a_visual_that_cannot_show_says_why() {
        let Err(Shown::Message { text, alert }) = shown_after(&failed(ErrorCode::Internal), false)
        else {
            panic!("a message");
        };
        assert!(alert);
        assert!(text.starts_with("Couldn’t load this visual: "), "{text}");
        assert_eq!(
            shown_after(&failed(ErrorCode::NotFound), true),
            Err(Shown::Message {
                text: "This visual is no longer available.".to_owned(),
                alert: false
            })
        );
        let long = "x".repeat(page::PAGE_CHARS + 1);
        assert!(matches!(
            shown_after(&Ok(artifact("html", &long)), false),
            Err(Shown::Message { alert: true, .. })
        ));
    }
}
