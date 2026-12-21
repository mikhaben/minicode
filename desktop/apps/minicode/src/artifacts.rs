use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, EventEmitter, IntoElement, ParentElement, Render,
    SharedString, Styled, Task, Window, div, list, prelude::*, px,
};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::artifacts::{
    Artifact, ArtifactIdParams, ArtifactKind, ArtifactsGet, ArtifactsRevisionParams,
    ArtifactsRevisionTopic,
};
use minicode_connection::minicode_protocol::{ErrorCode, Topic};
use minicode_markdown::Document;
use minicode_ui::code_block::CodePath;
use minicode_ui::document::DocumentList;
use minicode_ui::icon::HugeIcon;
use minicode_ui::markdown::MarkdownLook;
use minicode_ui::theme::theme;

use crate::machine::Machine;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_13, TextStep, TypeScaled};

pub const UNSUPPORTED: &str = "This version of Minicode can’t show this artifact.";

const STATE_TEXT: TextStep = PX_13;
const STATE_PAD: f32 = 24.;
const DOCUMENT_PAD_X: f32 = 24.;
const DOCUMENT_PAD_Y: f32 = 32.;

pub fn artifact_label(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Document => "Document",
        ArtifactKind::Html => "Visual",
        ArtifactKind::Unknown => "Artifact",
    }
}

pub fn artifact_icon(kind: ArtifactKind) -> HugeIcon {
    match kind {
        ArtifactKind::Html => HugeIcon::ChartBreakoutSquare,
        ArtifactKind::Document | ArtifactKind::Unknown => HugeIcon::File,
    }
}

pub fn artifact_icon_name(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Html => "artifact.html",
        ArtifactKind::Document | ArtifactKind::Unknown => "artifact.md",
    }
}

pub fn read_failed(noun: &str, error: &str) -> String {
    format!("Couldn’t load this {noun}: {error}")
}

pub fn gone(noun: &str) -> String {
    format!("This {noun} is no longer available.")
}

pub fn on_each_revision<V: 'static>(
    machine: &Machine,
    cx: &mut Context<V>,
    read: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Task<()> {
    on_each_step::<ArtifactsRevisionTopic, V>(machine, ArtifactsRevisionParams {}, cx, read)
}

pub fn on_each_step<T: Topic, V: 'static>(
    machine: &Machine,
    params: T::Params,
    cx: &mut Context<V>,
    read: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Task<()> {
    let subscribed = machine.subscribe::<T>(params, cx);
    cx.spawn(async move |entity, cx| {
        let Ok(mut subscription) = subscribed else {
            return;
        };
        while let Some(step) = subscription.next().await {
            let kept = entity.update(cx, |entity, cx| match step {
                Ok(Step::Snapshot { .. } | Step::Event { .. }) => {
                    read(entity, cx);
                    true
                }
                _ => false,
            });
            if !matches!(kept, Ok(true)) {
                return;
            }
        }
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtifactEvent {
    OpenFile { path: CodePath, cwd: Option<String> },
}

pub struct ArtifactPane {
    id: String,
    kind: ArtifactKind,
    machine: Machine,
    read: ArtifactRead,
    document: DocumentList,
    latest: u64,
    _follow: Task<()>,
}

impl EventEmitter<ArtifactEvent> for ArtifactPane {}

impl ArtifactPane {
    pub fn new(id: String, kind: ArtifactKind, machine: Machine, cx: &mut Context<Self>) -> Self {
        let follow = on_each_revision(&machine, cx, Self::read);
        Self {
            id,
            kind,
            machine,
            read: ArtifactRead::default(),
            document: DocumentList::default(),
            latest: 0,
            _follow: follow,
        }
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
        cx.spawn(async move |pane, cx| {
            let read = read.await;
            let _ = pane.update(cx, |pane, cx| {
                if request == pane.latest {
                    pane.answer(read, cx);
                }
            });
        })
        .detach();
    }

    fn answer(&mut self, read: Result<Artifact, CommandError>, cx: &mut Context<Self>) {
        self.read.answer(read);
        if let Ok((artifact, document)) = self.read.shown(self.kind) {
            self.document.sync(&artifact.body, document.blocks(), &[]);
        }
        cx.notify();
    }

    fn render_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme(cx);
        let look = Rc::new(MarkdownLook::minicode(&theme, mono_family(cx)));
        let cwd = self
            .read
            .artifact
            .as_ref()
            .and_then(|artifact| artifact.summary.source_cwd.clone());
        let link_cwd = cwd.clone();
        let opening = cx.entity().downgrade();
        let markdown = self
            .document
            .markdown(row, &format!("artifact-{}-", self.id), look.clone())
            .on_copy(|text, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()))
            })
            .on_code_path(move |path, _, cx| {
                let event = ArtifactEvent::OpenFile {
                    path: path.clone(),
                    cwd: cwd.clone(),
                };
                let _ = opening.update(cx, |_, cx| cx.emit(event));
            })
            .link_root(link_cwd.as_deref(), None);
        div()
            .px(px(DOCUMENT_PAD_X))
            .pt(self.document.gap(row, &look))
            .when(row == 0, |block| block.pt(px(DOCUMENT_PAD_Y)))
            .when(row + 1 == self.document.rows().len(), |block| {
                block.pb(px(DOCUMENT_PAD_Y))
            })
            .child(markdown)
            .into_any_element()
    }
}

#[derive(Default)]
struct ArtifactRead {
    artifact: Option<Artifact>,
    document: Option<Document>,
    loaded: bool,
    error: Option<String>,
}

impl ArtifactRead {
    fn answer(&mut self, read: Result<Artifact, CommandError>) {
        self.loaded = true;
        match read {
            Ok(artifact) => {
                self.document = (artifact.summary.kind == ArtifactKind::Document)
                    .then(|| Document::with_hard_breaks(&artifact.body));
                self.artifact = Some(artifact);
                self.error = None;
            }
            Err(CommandError::Server(wire)) if wire.code == ErrorCode::NotFound => {
                self.artifact = None;
                self.document = None;
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn shown(&self, kind: ArtifactKind) -> Result<(&Artifact, &Document), (String, bool)> {
        let Some(artifact) = &self.artifact else {
            let noun = artifact_label(kind).to_lowercase();
            return Err(match (&self.error, self.loaded) {
                (_, false) => (String::new(), false),
                (Some(error), true) => (read_failed(&noun, error), true),
                (None, true) => (gone(&noun), false),
            });
        };
        match &self.document {
            Some(document) => Ok((artifact, document)),
            None => Err((UNSUPPORTED.to_owned(), false)),
        }
    }
}

impl Render for ArtifactPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let selector = format!("artifact-view-{}", self.id);
        let frame = move || {
            let selector = selector.clone();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .size_full()
                .min_h_0()
        };
        let state = |text: String, alert: bool| {
            frame()
                .flex()
                .items_center()
                .justify_center()
                .p(px(STATE_PAD))
                .text_center()
                .text_step(STATE_TEXT)
                .text_color(theme.text_tertiary)
                .child(
                    div()
                        .id("artifact-state")
                        .debug_selector(|| "artifact-state".to_owned())
                        .role(if alert {
                            gpui::Role::Alert
                        } else {
                            gpui::Role::Status
                        })
                        .child(text),
                )
                .into_any_element()
        };
        if let Err((text, alert)) = self.read.shown(self.kind) {
            return state(text, alert);
        }
        frame()
            .text_color(theme.text_secondary)
            .child(
                list(
                    self.document.state().clone(),
                    cx.processor(|pane, row, _, cx| pane.render_row(row, cx)),
                )
                .size_full(),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_name_themselves_as_the_desktop_does() {
        assert_eq!(artifact_label(ArtifactKind::Document), "Document");
        assert_eq!(artifact_label(ArtifactKind::Html), "Visual");
        assert_eq!(artifact_label(ArtifactKind::Unknown), "Artifact");
        assert_eq!(
            artifact_icon(ArtifactKind::Html),
            HugeIcon::ChartBreakoutSquare
        );
    }

    fn artifact(kind: &str, body: &str) -> Artifact {
        serde_json::from_value(serde_json::json!({
            "id": "a1", "kind": kind, "title": "Plan", "sessionId": "s-1",
            "createdAt": 0, "updatedAt": 0, "body": body
        }))
        .expect("an artifact")
    }

    fn message(read: &ArtifactRead, kind: ArtifactKind) -> (String, bool) {
        read.shown(kind).expect_err("a message")
    }

    #[test]
    fn an_artifact_reads_blank_while_loading_and_names_a_failure_or_its_removal() {
        let mut read = ArtifactRead::default();
        assert_eq!(
            message(&read, ArtifactKind::Document),
            (String::new(), false)
        );
        read.answer(Err(CommandError::Server(
            minicode_connection::minicode_protocol::WireError::new(ErrorCode::Internal, "disk"),
        )));
        let (text, alert) = message(&read, ArtifactKind::Html);
        assert!(alert);
        assert!(text.starts_with("Couldn’t load this visual: "), "{text}");
        read.answer(Err(CommandError::Server(
            minicode_connection::minicode_protocol::WireError::new(ErrorCode::NotFound, "gone"),
        )));
        assert_eq!(
            message(&read, ArtifactKind::Document),
            ("This document is no longer available.".to_owned(), false)
        );
    }

    #[test]
    fn a_document_shows_its_lines_as_written_and_a_later_failure_keeps_it() {
        let mut read = ArtifactRead::default();
        read.answer(Ok(artifact("document", "One\ntwo")));
        let (_, document) = read.shown(ArtifactKind::Document).expect("the document");
        let lines = document.blocks()[0].block.clone();
        assert_eq!(
            lines,
            minicode_markdown::Document::with_hard_breaks("One\ntwo").blocks()[0].block
        );
        assert_ne!(
            lines,
            minicode_markdown::Document::new("One\ntwo").blocks()[0].block
        );
        read.answer(Err(CommandError::Server(
            minicode_connection::minicode_protocol::WireError::new(ErrorCode::Internal, "offline"),
        )));
        assert!(
            read.shown(ArtifactKind::Document).is_ok(),
            "the last good body stays"
        );
    }

    #[gpui::test]
    fn no_row_of_a_long_artifact_outgrows_its_viewport(cx: &mut gpui::TestAppContext) {
        use minicode_connection::machines::{MachineId, Machines};
        let runtime = minicode_connection::runtime().expect("synthetic runtime");
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let (pane, cx) = cx.add_window_view(|_, cx| {
            let machine = Machine {
                machines,
                id: MachineId::local(),
            };
            ArtifactPane::new("a1".into(), ArtifactKind::Document, machine, cx)
        });
        let fence = (0..120)
            .map(|line| format!("let line_{line} = {line};"))
            .collect::<Vec<_>>()
            .join("\n");
        let body = (0..4)
            .map(|part| format!("## Part {part}\n\nA paragraph.\n\n```rust\n{fence}\n```"))
            .collect::<Vec<_>>()
            .join("\n\n");
        pane.update(cx, |pane, cx| {
            pane.answer(Ok(artifact("document", &body)), cx)
        });
        let rows = pane.read_with(cx, |pane, _| pane.document.state().item_count());
        assert!(rows > 20, "each fence is split into pieces");
        for item_ix in (0..rows).step_by(3) {
            pane.update(cx, |pane, _| {
                pane.document.state().scroll_to(gpui::ListOffset {
                    item_ix,
                    offset_in_item: px(0.),
                })
            });
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let tall = pane.read_with(cx, |pane, _| pane.document.list().record_tall_rows());
            assert_eq!(tall, 0, "a row from {item_ix} outgrew the artifact pane");
        }
    }

    #[test]
    fn an_artifact_tab_is_named_by_its_title_or_else_its_kind() {
        use minicode_app_client::rules::workspace_tabs::{ArtifactTabSource, new_artifact_tab};
        let tab = |title: &str| {
            new_artifact_tab(
                "t".into(),
                ArtifactTabSource {
                    id: "a1".into(),
                    title: title.into(),
                    kind: ArtifactKind::Html,
                    env: Some(String::new()),
                },
                "/work",
            )
        };
        assert_eq!(crate::workspace::tabs::file_label(&tab(" Plan ")), "Plan");
        assert_eq!(crate::workspace::tabs::file_label(&tab("  ")), "Visual");
        assert_eq!(tab("x").artifact.and_then(|artifact| artifact.env), None);
    }
}
