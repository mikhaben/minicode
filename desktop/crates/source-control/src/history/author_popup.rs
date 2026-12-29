use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Styled, Task, Window, div, px, size,
};
use minicode_app_client::rules::git_rules::commit_labels::commit_labels;
use minicode_app_client::rules::time::format_day_time;
use minicode_connection::minicode_protocol::git::{
    GitCommit, GitCommitFiles, GitCommitFilesMethod, GitCommitParams,
};
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::focus::ButtonFocus;
use minicode_ui::popover::{
    Align, Anchor, AnchorSlot, Dismiss, Popover, PopoverOptions, Side, place,
};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};

use super::commit_card::{ABOUT_FLOOR, CARD_PAD, Details, about, author_email, committer_value};
use super::{HistoryGraph, initials};
use minicode_app_core::avatar::avatar_or_text;

const POPUP_WIDTH: f32 = 240.;
const POPUP_AVATAR: f32 = 32.;
const POPUP_AVATAR_TEXT: f32 = 12.;
const FACT_HEIGHT: f32 = 22.;
const COUNTING: &str = "…";
pub(super) const UNAVAILABLE: &str = "Unavailable";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Changed {
    Counting,
    Counted {
        files: usize,
        additions: u64,
        deletions: u64,
    },
    Unavailable,
}

impl Changed {
    fn of(listed: &GitCommitFiles) -> Self {
        Changed::Counted {
            files: listed.files.len(),
            additions: listed.files.iter().map(|file| file.additions).sum(),
            deletions: listed.files.iter().map(|file| file.deletions).sum(),
        }
    }

    pub(super) fn spoken(self) -> String {
        match self {
            Changed::Counting => COUNTING.to_owned(),
            Changed::Unavailable => UNAVAILABLE.to_owned(),
            Changed::Counted {
                files,
                additions,
                deletions,
            } => format!("{} +{additions} −{deletions}", files_word(files)),
        }
    }
}

fn files_word(files: usize) -> String {
    match files {
        1 => "1 file".to_owned(),
        files => format!("{files} files"),
    }
}

pub(super) struct AuthorPopup {
    owner: Option<String>,
    open: bool,
    anchor: AnchorSlot,
    heading: AnchorSlot,
    facts: AnchorSlot,
    focus: ButtonFocus,
    changes: HashMap<String, Changed>,
    _counting: HashMap<String, Task<()>>,
    pub(super) details: HashMap<String, Details>,
    pub(super) _reading: HashMap<String, Task<()>>,
    pub(super) copied: Option<String>,
    pub(super) _copied: Option<Task<()>>,
}

impl AuthorPopup {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            owner: None,
            open: false,
            anchor: AnchorSlot::default(),
            heading: AnchorSlot::default(),
            facts: AnchorSlot::default(),
            focus: ButtonFocus::new(cx),
            changes: HashMap::new(),
            _counting: HashMap::new(),
            details: HashMap::new(),
            _reading: HashMap::new(),
            copied: None,
            _copied: None,
        }
    }
}

impl HistoryGraph {
    pub(super) fn author_popup_open(&self, sha: &str) -> bool {
        self.popup.open && self.popup.owner.as_deref() == Some(sha)
    }

    pub(super) fn author_focus(&self, sha: &str) -> Option<&ButtonFocus> {
        (self.popup.owner.as_deref() == Some(sha)).then_some(&self.popup.focus)
    }

    pub(super) fn author_anchor(&self, sha: &str) -> Option<AnchorSlot> {
        self.author_popup_open(sha)
            .then(|| self.popup.anchor.clone())
    }

    pub(super) fn changed(&self, sha: &str) -> Option<Changed> {
        self.popup.changes.get(sha).copied()
    }

    pub(super) fn toggle_author(&mut self, sha: &str, cx: &mut Context<Self>) {
        if self.author_popup_open(sha) {
            self.close_author(cx);
            return;
        }
        self.popup.owner = Some(sha.to_owned());
        self.popup.open = true;
        self.popup.anchor = AnchorSlot::default();
        self.count_changes(sha, cx);
        self.read_details(sha, cx);
        cx.notify();
    }

    pub(super) fn close_author(&mut self, cx: &mut Context<Self>) {
        if self.popup.open {
            self.popup.open = false;
            cx.notify();
        }
    }

    pub(super) fn keep_author_popup_on_listed_commits(&mut self) {
        let listed = self
            .popup
            .owner
            .as_ref()
            .is_some_and(|sha| self.rows.iter().any(|row| &row.commit.sha == sha));
        if !listed {
            self.popup.owner = None;
            self.popup.open = false;
        }
    }

    fn count_changes(&mut self, sha: &str, cx: &mut Context<Self>) {
        if matches!(
            self.changed(sha),
            Some(Changed::Counting | Changed::Counted { .. })
        ) {
            return;
        }
        self.popup.changes.insert(sha.to_owned(), Changed::Counting);
        let listed = self.machine.request::<GitCommitFilesMethod>(
            GitCommitParams {
                cwd: self.cwd.clone(),
                sha: sha.to_owned(),
            },
            cx,
        );
        let key = sha.to_owned();
        let counting = cx.spawn(async move |graph, cx| {
            let changed = match listed.await {
                Ok(listed) => Changed::of(&listed),
                Err(_) => Changed::Unavailable,
            };
            let _ = graph.update(cx, |graph, cx| {
                graph.popup.changes.insert(key.clone(), changed);
                graph.popup._counting.remove(&key);
                cx.notify();
            });
        });
        self.popup._counting.insert(sha.to_owned(), counting);
    }

    fn card_side(&self, window: &Window) -> Side {
        let measured = (
            self.popup.anchor.bounds(),
            self.popup.heading.bounds(),
            self.popup.facts.bounds(),
        );
        let (Some(anchor), Some(heading), Some(facts)) = measured else {
            return Side::Top;
        };
        let floor = heading.size.height + facts.size.height + px(ABOUT_FLOOR);
        let above = place(
            anchor,
            size(px(POPUP_WIDTH), floor),
            window.viewport_size(),
            card_options(Side::Top),
        );
        match above.max_height >= floor {
            true => Side::Top,
            false => Side::Left,
        }
    }

    pub(super) fn render_author_popup(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sha = self.popup.owner.as_deref().filter(|_| self.popup.open)?;
        let row = self.rows.iter().find(|row| row.commit.sha == sha)?;
        let commit = &row.commit;
        let labels = commit_labels(&row.item.refs, self.branch.as_deref());
        let graph = cx.weak_entity();
        let card = div()
            .id("history-author-card")
            .debug_selector(|| "history-author-popup".to_owned())
            .named(Role::Dialog, commit.author.clone())
            .flex()
            .flex_col()
            .min_h_0()
            .text_color(theme.text)
            .child(self.author_heading(commit, theme))
            .child(about(commit, self.details(sha), &labels, theme))
            .child(self.author_facts(commit, theme, cx));
        Some(
            Popover::new(
                SharedString::from(format!("history-author-popup-{sha}")),
                Anchor::Slot(self.popup.anchor.clone()),
            )
            .options(card_options(self.card_side(window)))
            .autofocus()
            .on_dismiss(move |reason, window, cx| {
                let _ = graph.update(cx, |graph, cx| {
                    graph.close_author(cx);
                    if reason == Dismiss::Escape {
                        graph.popup.focus.focus(window, cx);
                    }
                });
            })
            .child(card)
            .into_any_element(),
        )
    }

    fn author_heading(&self, commit: &GitCommit, theme: &Theme) -> impl IntoElement + use<> {
        let login = self
            .known_author(commit)
            .and_then(|author| author.login.clone());
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .flex_shrink_0()
            .relative()
            .child(self.popup.heading.probe())
            .p(px(CARD_PAD))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .child(avatar_or_text(
                initials(&commit.author),
                self.author_avatar(commit),
                POPUP_AVATAR,
                POPUP_AVATAR_TEXT,
                theme,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_step(PX_13)
                            .font_weight(FontWeight::MEDIUM)
                            .child(commit.author.clone()),
                    )
                    .children(login.map(|login| {
                        div()
                            .debug_selector(|| "history-author-login".to_owned())
                            .truncate()
                            .text_step(PX_12)
                            .text_color(theme.text_tertiary)
                            .child(format!("@{login}"))
                    }))
                    .children(author_email(&commit.author_email, theme)),
            )
    }

    fn author_facts(
        &self,
        commit: &GitCommit,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let changed = self.changed(&commit.sha).unwrap_or(Changed::Counting);
        let committed = format_day_time(
            commit.timestamp.saturating_mul(1000),
            (self.now)(),
            self.clock.format,
            &self.clock.tz,
            self.clock.text.as_ref(),
        );
        let sha = self.sha_value(commit, cx);
        let committed_by = self.committed_by(commit);
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .relative()
            .child(self.popup.facts.probe())
            .px(px(CARD_PAD))
            .py(px(8.))
            .text_step(PX_12)
            .child(fact("Commit", &commit.short_sha, sha, theme))
            .child(fact(
                "Changed",
                &changed.spoken(),
                changed_value(changed, theme),
                theme,
            ))
            .child(fact(
                "Committed",
                &committed,
                committed.clone().into_any_element(),
                theme,
            ))
            .children(committed_by.map(|(name, email)| {
                fact(
                    "Committed by",
                    &name,
                    committer_value(name.clone(), email, theme),
                    theme,
                )
                .into_any_element()
            }))
            .children(
                self.branch
                    .as_ref()
                    .map(|branch| fact("Branch", branch, branch.clone().into_any_element(), theme)),
            )
    }
}

fn card_options(side: Side) -> PopoverOptions {
    PopoverOptions {
        side,
        align: Align::Center,
        width: Some(px(POPUP_WIDTH)),
        ..PopoverOptions::default()
    }
}

fn changed_value(changed: Changed, theme: &Theme) -> AnyElement {
    let Changed::Counted {
        files,
        additions,
        deletions,
    } = changed
    else {
        return div()
            .text_color(theme.text_tertiary)
            .child(changed.spoken())
            .into_any_element();
    };
    div()
        .flex()
        .gap(px(6.))
        .child(files_word(files))
        .child(div().text_color(theme.done).child(format!("+{additions}")))
        .child(
            div()
                .text_color(theme.failed)
                .child(format!("−{deletions}")),
        )
        .into_any_element()
}

fn fact(label: &'static str, spoken: &str, value: AnyElement, theme: &Theme) -> impl IntoElement {
    div()
        .id(label)
        .debug_selector(move || format!("history-author-fact-{label}"))
        .named(Role::Group, format!("{label} {spoken}"))
        .flex()
        .h(px(FACT_HEIGHT))
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex_shrink_0()
                .text_color(theme.text_tertiary)
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme.text)
                .child(value),
        )
}
