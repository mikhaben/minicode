use gpui::{
    AnyElement, ClipboardItem, Context, ElementId, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use minicode_app_client::rules::git_rules::commit_labels::CommitLabel;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::ErrorCode;
use minicode_connection::minicode_protocol::git::{
    GitCommit, GitCommitDetails, GitCommitDetailsMethod, GitCommitParams,
};
use minicode_theme::Theme;
use minicode_ui::font::mono_family;
use minicode_ui::icon::HugeIcon;
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};
use minicode_ui::{IconButton, IconButtonSize};

use super::HistoryGraph;
use super::author_popup::UNAVAILABLE;
use super::labels::{LABEL_GAP, named_label};
use minicode_app_core::controls::COPIED_FOR;

pub(super) const CARD_PAD: f32 = 12.;
const ABOUT_MAX: f32 = 260.;
pub(super) const ABOUT_FLOOR: f32 = 42.;
const SECTION_GAP: f32 = 6.;
const COPY_ICON: f32 = 12.;
const COPY_GAP: f32 = 4.;
const BODY_LIMIT_BYTES: &str = "19,000";
const COPY: &str = "Copy commit id";
const COPIED: &str = "Copied";
const UNKNOWN_METHOD: &str = "unknown_method";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Details {
    Reading,
    Read(GitCommitDetails),
    Unsupported,
    Unavailable,
}

impl Details {
    fn of(read: Result<GitCommitDetails, CommandError>) -> Self {
        match read {
            Ok(details) => Details::Read(details),
            Err(CommandError::Server(wire))
                if wire.code == ErrorCode::NotFound
                    && matches!(wire.reason.as_deref(), None | Some(UNKNOWN_METHOD)) =>
            {
                Details::Unsupported
            }
            Err(_) => Details::Unavailable,
        }
    }
}

impl HistoryGraph {
    pub(super) fn details(&self, sha: &str) -> Option<&Details> {
        self.popup.details.get(sha)
    }

    pub(super) fn read_details(&mut self, sha: &str, cx: &mut Context<Self>) {
        if matches!(self.details(sha), Some(Details::Reading | Details::Read(_))) {
            return;
        }
        self.popup.details.insert(sha.to_owned(), Details::Reading);
        let read = self.machine.request::<GitCommitDetailsMethod>(
            GitCommitParams {
                cwd: self.cwd.clone(),
                sha: sha.to_owned(),
            },
            cx,
        );
        let key = sha.to_owned();
        let reading = cx.spawn(async move |graph, cx| {
            let details = Details::of(read.await);
            let _ = graph.update(cx, |graph, cx| {
                graph.popup.details.insert(key.clone(), details);
                graph.popup._reading.remove(&key);
                cx.notify();
            });
        });
        self.popup._reading.insert(sha.to_owned(), reading);
    }

    pub(super) fn copy_sha(&mut self, sha: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(sha.clone()));
        self.popup.copied = Some(sha);
        self.popup._copied = Some(cx.spawn(async move |graph, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = graph.update(cx, |graph, cx| {
                graph.popup.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn sha_value(&self, commit: &GitCommit, cx: &mut Context<Self>) -> AnyElement {
        let copied = self.popup.copied.as_deref() == Some(commit.sha.as_str());
        let sha = commit.sha.clone();
        div()
            .flex()
            .items_center()
            .gap(px(COPY_GAP))
            .child(
                div()
                    .font_family(mono_family(cx))
                    .child(commit.short_sha.clone()),
            )
            .child(
                div()
                    .debug_selector(|| "history-author-copy".to_owned())
                    .child(
                        IconButton::new(
                            "history-author-copy-sha",
                            if copied {
                                HugeIcon::Check
                            } else {
                                HugeIcon::Copy
                            },
                            px(COPY_ICON),
                            if copied { COPIED } else { COPY },
                        )
                        .size(IconButtonSize::Tiny)
                        .on_click(
                            cx.listener(move |graph, _, _, cx| graph.copy_sha(sha.clone(), cx)),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn committed_by(&self, commit: &GitCommit) -> Option<(String, String)> {
        let Some(Details::Read(details)) = self.details(&commit.sha) else {
            return None;
        };
        let committer = &details.committer;
        let same = committer.name == commit.author
            && committer.email.eq_ignore_ascii_case(&commit.author_email);
        (!same).then(|| (committer.name.clone(), committer.email.clone()))
    }
}

pub(super) fn about(
    commit: &GitCommit,
    details: Option<&Details>,
    labels: &[CommitLabel],
    theme: &Theme,
) -> impl IntoElement + use<> {
    let read = match details {
        Some(Details::Read(details)) => Some(details.clone()),
        _ => None,
    };
    let body = read.as_ref().filter(|details| !details.body.is_empty());
    let unavailable = matches!(details, Some(Details::Unavailable));
    let title = if commit.subject.is_empty() {
        commit.short_sha.clone()
    } else {
        commit.subject.clone()
    };
    div()
        .id("history-author-about")
        .debug_selector(|| "history-author-about".to_owned())
        .flex()
        .flex_col()
        .min_h_0()
        .max_h(px(ABOUT_MAX))
        .overflow_y_scroll()
        .gap(px(SECTION_GAP))
        .p(px(CARD_PAD))
        .border_b_1()
        .border_color(theme.stroke_separator)
        .child(
            div()
                .debug_selector(|| "history-author-title".to_owned())
                .flex_shrink_0()
                .text_step(PX_13)
                .text_color(theme.text)
                .child(title),
        )
        .children(body.map(|details| {
            div()
                .debug_selector(|| "history-author-body".to_owned())
                .flex_shrink_0()
                .text_step(PX_12)
                .text_color(theme.text_secondary)
                .child(details.body.clone())
                .children(details.truncated.then(|| {
                    div()
                        .debug_selector(|| "history-author-body-cut".to_owned())
                        .pt(px(SECTION_GAP))
                        .text_color(theme.text_tertiary)
                        .child(format!("Message cut at {BODY_LIMIT_BYTES} bytes"))
                }))
        }))
        .children(unavailable.then(|| {
            div()
                .debug_selector(|| "history-author-unavailable".to_owned())
                .flex_shrink_0()
                .text_step(PX_12)
                .text_color(theme.text_tertiary)
                .child(UNAVAILABLE)
        }))
        .children((!labels.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .flex_shrink_0()
                .gap(px(LABEL_GAP))
                .children(labels.iter().enumerate().map(|(slot, label)| {
                    named_label(
                        format!("history-author-label-{slot}"),
                        format!("history-author-label-name-{slot}"),
                        ElementId::NamedInteger("history-author-label".into(), slot as u64),
                        label,
                        label.spoken(),
                        theme,
                    )
                }))
        }))
}

pub(super) fn committer_value(name: String, email: String, theme: &Theme) -> AnyElement {
    let shown = div()
        .id("history-committer")
        .child(name)
        .text_color(theme.text);
    match email.is_empty() {
        true => shown.into_any_element(),
        false => shown
            .tooltip(minicode_ui::tooltip::tooltip(email))
            .into_any_element(),
    }
}

pub(super) fn author_email(email: &str, theme: &Theme) -> Option<impl IntoElement + use<>> {
    (!email.is_empty()).then(|| {
        div()
            .debug_selector(|| "history-author-email".to_owned())
            .truncate()
            .text_step(PX_12)
            .text_color(theme.text_tertiary)
            .child(email.to_owned())
    })
}
