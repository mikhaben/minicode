use minicode_ui::focus::{Reachable, minicode_outline};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, EventEmitter, Focusable,
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox::{
    format_relative_time, gitlab_attention_label, item_ref, kind_label, review_decision_label,
    status_mark,
};
use minicode_app_client::rules::inbox_media::{BodyPart, avatar_url, body_parts};
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::inbox::{
    InboxCommentParams, InboxCommentPost, InboxDetails, InboxDetailsParams, InboxItem, InboxKind,
    InboxThread, InboxThreadGet, InboxThreadParams, ItemDetails, ItemRef, WorkItemKind,
};
use minicode_markdown::{Document, TopBlock};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::markdown::{Markdown, MarkdownLook};
use minicode_ui::popover::AnchorSlot;
use minicode_ui::{Field, FieldEvent, FieldKind, forge_mark};

use crate::inbox::InboxProjectRow;
use crate::inbox::card::{status_glyph, status_ink};
use crate::inbox::comments::{TimelineItem, timeline};
use crate::inbox::detail_rows::SummaryRows;
use crate::inbox::media::{MediaLoad, avatar, media_block, media_load};
use crate::inbox::pr::PrPane;
use crate::inbox::state::InboxState;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_12, TypeScaled};

pub const NO_DESCRIPTION: &str = "No description";
pub const UNASSIGNED: &str = "Unassigned";
pub const MAY_HAVE_POSTED: &str =
    "Your comment may have been posted. Check the refreshed thread before posting again.";
const COPIED_FOR: std::time::Duration = std::time::Duration::from_secs(2);
pub const CONTENT_WIDTH: f32 = 1024.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyTarget {
    pub id: String,
    pub author: String,
    pub thread_id: String,
}

#[derive(Clone)]
pub enum Rendered {
    Markdown(Vec<Arc<TopBlock>>),
    Media { url: String, alt: String },
}

pub fn rendered(body: &str) -> Vec<Rendered> {
    body_parts(body)
        .into_iter()
        .map(|part| match part {
            BodyPart::Markdown(text) => Rendered::Markdown(Document::new(&text).blocks().to_vec()),
            BodyPart::Media { url, alt } => Rendered::Media { url, alt },
        })
        .collect()
}

pub fn is_uncertain(error: &CommandError) -> bool {
    match error {
        CommandError::Uncertain { .. } => true,
        CommandError::Server(error) => error.uncertain,
        _ => false,
    }
}

pub struct Read<T> {
    pub data: Option<T>,
    pub loading: bool,
    pub error: Option<String>,
}

impl<T> Default for Read<T> {
    fn default() -> Self {
        Self {
            data: None,
            loading: true,
            error: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetailEvent {
    Commented,
    ItemChanged(Box<InboxItem>),
    Start(Box<InboxItem>),
    Discuss,
    OpenSession(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedSession {
    pub id: String,
    pub title: String,
    pub archived: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetailContext {
    pub panel: bool,
    pub start: bool,
    pub discuss: bool,
    pub projects: Vec<InboxProjectRow>,
    pub cwd: String,
    pub related: Vec<RelatedSession>,
}

pub struct InboxDetail {
    pub(super) cache_key: String,
    pub(super) item: InboxItem,
    pub(super) state: Entity<InboxState>,
    pub(super) details: Read<ItemDetails>,
    pub(super) thread: Read<InboxThread>,
    pub(super) description: Vec<Rendered>,
    pub(super) timeline: Rc<[TimelineItem]>,
    pub(super) summary: SummaryRows,
    pub(super) bodies: HashMap<String, Vec<Rendered>>,
    pub(super) expanded: HashSet<String>,
    pub(super) heights: Rc<RefCell<HashMap<String, f32>>>,
    pub(super) reply_to: Option<ReplyTarget>,
    pub(super) comment: Entity<Field>,
    pub(super) posting: bool,
    pub(super) post_error: Option<String>,
    pub(super) uncertain_body: Option<String>,
    pub(super) pr: Option<PrPane>,
    pub(super) context: DetailContext,
    pub(super) start_project: String,
    pub(super) picking_project: bool,
    pub(super) project_active: usize,
    pub(super) project_activity: minicode_ui::menu::picker::PickerActivity,
    pub(super) picker_anchor: AnchorSlot,
    pub(super) description_open: bool,
    copied: bool,
    _reads: Vec<Task<()>>,
    _post: Option<Task<()>>,
    _copied: Option<Task<()>>,
    _comment: Subscription,
}

impl EventEmitter<DetailEvent> for InboxDetail {}

pub fn item_params(item: &InboxItem) -> ItemRef {
    ItemRef {
        cwd: (item.provider.as_str() == "github").then(|| item.project_path.clone()),
        repo: Some(item.repo.clone()),
        kind: Some(match item.kind {
            InboxKind::Pr => WorkItemKind::Pr,
            _ => WorkItemKind::Issue,
        }),
        number: Some(item.number),
    }
}

impl InboxDetail {
    pub fn new(
        item: InboxItem,
        state: Entity<InboxState>,
        context: DetailContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let comment = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label("Comment");
            field.set_placeholder(comment_placeholder(false), cx);
            field
        });
        let submitted = cx.subscribe_in(
            &comment,
            window,
            |detail, field, event: &FieldEvent, window, cx| match event {
                FieldEvent::SubmitSecondary => detail.post(cx),
                FieldEvent::Submit => field.read(cx).focus_handle(cx).dispatch_action(
                    &minicode_ui::field::Newline,
                    window,
                    cx,
                ),
                FieldEvent::Changed => cx.notify(),
            },
        );
        let mut detail = Self {
            cache_key: super::read_cache::key(&state.read(cx).machine().id.0, &item, cx),
            item,
            state,
            details: Read::default(),
            thread: Read::default(),
            description: Vec::new(),
            timeline: Rc::from(Vec::new()),
            summary: SummaryRows::default(),
            bodies: HashMap::new(),
            expanded: HashSet::new(),
            heights: Rc::default(),
            reply_to: None,
            comment,
            posting: false,
            post_error: None,
            uncertain_body: None,
            pr: None,
            start_project: default_project(&context),
            context,
            picking_project: false,
            project_active: 0,
            project_activity: Default::default(),
            picker_anchor: AnchorSlot::default(),
            description_open: false,
            copied: false,
            _reads: Vec::new(),
            _post: None,
            _copied: None,
            _comment: submitted,
        };
        let machine = detail.state.read(cx).machine().clone();
        let key = detail.cache_key.clone();
        let (details, thread) = detail.state.update(cx, |state, _| {
            (state.details.recall(&key), state.threads.recall(&key))
        });
        if let Some(details) = details {
            detail.description = rendered(&details.body);
            detail.details.data = Some(details);
        }
        if let Some(thread) = thread {
            detail.restore_thread(thread);
        }
        detail.pr = PrPane::new(&detail.item, machine, cx);
        detail.reload(cx);
        if detail.context.panel && detail.pr.is_some() {
            detail.read_diff(cx);
        }
        detail.sync_pr_item(cx);
        detail
    }

    pub fn item(&self) -> &InboxItem {
        &self.item
    }

    pub fn context(&self) -> &DetailContext {
        &self.context
    }

    pub fn set_related(&mut self, related: Vec<RelatedSession>, cx: &mut Context<Self>) {
        if self.context.related != related {
            self.context.related = related;
            cx.notify();
        }
    }

    pub fn details(&self) -> &Read<ItemDetails> {
        &self.details
    }

    pub fn thread(&self) -> &Read<InboxThread> {
        &self.thread
    }

    pub fn description_parts(&self) -> &[Rendered] {
        &self.description
    }

    pub fn comment_field(&self) -> &Entity<Field> {
        &self.comment
    }

    pub fn post_error(&self) -> Option<&str> {
        self.post_error.as_deref()
    }

    pub fn set_item(&mut self, item: InboxItem, cx: &mut Context<Self>) {
        self.item = item;
        self.sync_pr_item(cx);
        cx.notify();
    }

    pub(super) fn branch_refs(&self) -> (String, String) {
        let details = self.details.data.as_ref();
        let thread = self.thread.data.as_ref();
        let pick = |own: Option<&str>, other: Option<&str>| {
            let own = own.unwrap_or_default().trim();
            if own.is_empty() {
                other.unwrap_or_default().trim().to_owned()
            } else {
                own.to_owned()
            }
        };
        (
            pick(
                details.map(|details| details.base_ref_name.as_str()),
                thread.map(|thread| thread.base_ref_name.as_str()),
            ),
            pick(
                details.map(|details| details.head_ref_name.as_str()),
                thread.map(|thread| thread.head_ref_name.as_str()),
            ),
        )
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let machine = self.state.read(cx).machine().clone();
        let provider = self.item.provider;
        let item = item_params(&self.item);
        let key = self.cache_key.clone();
        let max_age_ms = self.context.panel.then_some(30_000);
        self.details.loading = self.details.data.is_none();
        self.thread.loading = self.thread.data.is_none();
        let (details_fresh, thread_fresh) = {
            let state = self.state.read(cx);
            (
                self.context.panel && state.details.fresh(&key),
                self.context.panel && state.threads.fresh(&key),
            )
        };
        let saved_details = self.details.data.clone();
        let saved_thread = self.thread.data.clone();
        let details = if details_fresh {
            Task::ready(Ok(saved_details.expect("a fresh detail is cached")))
        } else {
            machine.request::<InboxDetails>(
                InboxDetailsParams {
                    provider,
                    item: item.clone(),
                    max_age_ms,
                },
                cx,
            )
        };
        let thread = if thread_fresh {
            Task::ready(Ok(saved_thread.expect("a fresh thread is cached")))
        } else {
            machine.request::<InboxThreadGet>(
                InboxThreadParams {
                    provider,
                    item,
                    force: None,
                    max_age_ms,
                },
                cx,
            )
        };
        self._reads = vec![
            cx.spawn(async move |detail, cx| {
                let answer = details.await;
                let _ = detail.update(cx, |detail, cx| {
                    detail.details.loading = false;
                    match answer {
                        Ok(details) => {
                            if !details_fresh {
                                detail.state.update(cx, |state, _| {
                                    state
                                        .details
                                        .remember(detail.cache_key.clone(), details.clone())
                                });
                            }
                            let same = detail
                                .details
                                .data
                                .as_ref()
                                .is_some_and(|known| known.body == details.body);
                            if !same {
                                detail.description = rendered(&details.body);
                            }
                            detail.details.data = Some(details);
                            detail.details.error = None;
                        }
                        Err(error) if detail.details.data.is_none() => {
                            detail.details.error = Some(error.to_string())
                        }
                        Err(_) => {}
                    }
                    detail.sync_pr_item(cx);
                    cx.notify();
                });
            }),
            self.read_thread(thread, !thread_fresh, cx),
        ];
        self.reload_pr(cx);
        cx.notify();
    }

    fn read_thread(
        &mut self,
        thread: Task<Result<InboxThread, CommandError>>,
        remember: bool,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |detail, cx| {
            let answer = thread.await;
            let _ = detail.update(cx, |detail, cx| {
                detail.thread.loading = false;
                match answer {
                    Ok(thread) if remember => detail.take_thread(thread, cx),
                    Ok(thread) => detail.restore_thread(thread),
                    Err(error) if detail.thread.data.is_none() => {
                        detail.thread.error = Some(error.to_string())
                    }
                    Err(_) => {}
                }
                detail.sync_pr_item(cx);
                cx.notify();
            });
        })
    }

    fn take_thread(&mut self, thread: InboxThread, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| {
            state
                .threads
                .remember(self.cache_key.clone(), thread.clone())
        });
        self.restore_thread(thread);
    }

    pub(super) fn restore_thread(&mut self, thread: InboxThread) {
        self.thread.error = None;
        if self.thread.data.as_ref() == Some(&thread) {
            return;
        }
        self.timeline = timeline(&thread).into();
        self.bodies.clear();
        let mut stack = thread.comments.iter().collect::<Vec<_>>();
        while let Some(comment) = stack.pop() {
            self.bodies
                .insert(comment.id.clone(), rendered(&comment.body));
            stack.extend(comment.replies.iter());
        }
        self.thread.data = Some(thread);
    }

    fn forced_thread(&self, cx: &App) -> Task<Result<InboxThread, CommandError>> {
        self.state.read(cx).machine().request::<InboxThreadGet>(
            InboxThreadParams {
                provider: self.item.provider,
                item: item_params(&self.item),
                force: Some(true),
                max_age_ms: None,
            },
            cx,
        )
    }

    pub fn reply(&mut self, target: ReplyTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_to = Some(target);
        self.comment.update(cx, |field, cx| {
            field.set_placeholder(comment_placeholder(true), cx)
        });
        window.focus(&self.comment.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub fn cancel_reply(&mut self, cx: &mut Context<Self>) {
        self.reply_to = None;
        self.post_error = None;
        self.comment.update(cx, |field, cx| {
            field.set_placeholder(comment_placeholder(false), cx)
        });
        cx.notify();
    }

    pub fn can_post(&self, cx: &App) -> bool {
        let body = self.comment.read(cx).text().trim();
        !body.is_empty() && self.uncertain_body.as_deref() != Some(body) && !self.posting
    }

    pub fn post(&mut self, cx: &mut Context<Self>) {
        if !self.can_post(cx) {
            return;
        }
        let body = self.comment.read(cx).text().trim().to_owned();
        self.set_posting(true, cx);
        self.post_error = None;
        let request = self.state.read(cx).machine().request::<InboxCommentPost>(
            InboxCommentParams {
                provider: self.item.provider,
                item: item_params(&self.item),
                body: body.clone(),
                reply_to: self
                    .reply_to
                    .as_ref()
                    .map(|target| target.thread_id.trim().to_owned())
                    .filter(|thread| !thread.is_empty()),
            },
            cx,
        );
        self._post = Some(cx.spawn(async move |detail, cx| {
            let answer = request.await;
            let refresh = detail.update(cx, |detail, cx| detail.forced_thread(cx));
            let Ok(refresh) = refresh else {
                return;
            };
            match answer {
                Ok(_) => {
                    let _ = detail.update(cx, |detail, cx| {
                        let item = detail.item.clone();
                        detail.state.update(cx, |state, _| {
                            state.record_self_activity(&item, minicode_app_core::clock::unix_ms())
                        });
                        detail.comment.update(cx, |field, cx| field.set_text("", cx));
                        detail.cancel_reply(cx);
                        cx.emit(DetailEvent::Commented);
                    });
                    let read = refresh.await;
                    let _ = detail.update(cx, |detail, cx| {
                        match read {
                            Ok(thread) => detail.take_thread(thread, cx),
                            Err(error) => detail.post_error = Some(error.to_string()),
                        }
                        detail.set_posting(false, cx);
                        cx.notify();
                    });
                }
                Err(error) if is_uncertain(&error) => {
                    let read = refresh.await;
                    let _ = detail.update(cx, |detail, cx| {
                        detail.uncertain_body = Some(body);
                        detail.post_error = Some(match read {
                            Ok(thread) => {
                                detail.take_thread(thread, cx);
                                MAY_HAVE_POSTED.to_owned()
                            }
                            Err(refresh) => format!(
                                "Your comment may have been posted. Could not refresh the thread: {refresh}. Check it before posting again."
                            ),
                        });
                        detail.set_posting(false, cx);
                        cx.notify();
                    });
                }
                Err(error) => {
                    let _ = detail.update(cx, |detail, cx| {
                        detail.post_error = Some(error.to_string());
                        detail.set_posting(false, cx);
                        cx.notify();
                    });
                }
            }
        }));
        cx.notify();
    }

    fn set_posting(&mut self, posting: bool, cx: &mut Context<Self>) {
        self.posting = posting;
        self.comment
            .update(cx, |field, cx| field.set_disabled(posting, cx));
    }

    fn copy_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(branch));
        minicode_app_core::sound::play_ui_sound(minicode_app_core::sound::UiSound::Scan, cx);
        self.copied = true;
        self._copied = Some(cx.spawn(async move |detail, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = detail.update(cx, |detail, cx| {
                detail.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn media(&self, url: &str, cx: &mut App) -> MediaLoad {
        media_load(&self.state, url, cx)
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn description_open(&self) -> bool {
        self.description_open
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn set_test_description(&mut self, body: &str, cx: &mut Context<Self>) {
        assert!(self.context.panel);
        self.details.data.as_mut().expect("details").body = body.to_owned();
        self.description = rendered(body);
        cx.notify();
    }

    pub(super) fn person(
        &self,
        name: &str,
        avatar_src: &str,
        size: f32,
        font: f32,
        theme: &Theme,
    ) -> AnyElement {
        avatar(
            name,
            &avatar_url(self.item.provider.as_str(), name, avatar_src),
            size,
            font,
            theme,
        )
    }

    pub(super) fn body(
        &self,
        id: &str,
        parts: &[Rendered],
        theme: &Theme,
        cx: &mut App,
    ) -> AnyElement {
        let look = body_look(theme, cx);
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .text_color(theme.text_secondary)
            .children(parts.iter().enumerate().map(|(index, part)| {
                #[cfg(any(test, feature = "testing"))]
                gpui::frame_stats::count("inbox body parts built");
                match part {
                    Rendered::Markdown(blocks) => Markdown::new(
                        SharedString::from(format!("{id}-md-{index}")),
                        blocks.clone(),
                        look.clone(),
                    )
                    .on_copy(|text, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()))
                    })
                    .into_any_element(),
                    Rendered::Media { url, alt } => media_block(
                        format!("{id}-media-{index}"),
                        url,
                        alt,
                        self.media(url, cx),
                        self.state.downgrade(),
                        theme,
                    ),
                }
            }))
            .into_any_element()
    }

    pub(super) fn identity(&self, theme: &Theme) -> impl IntoElement + use<> {
        let item = &self.item;
        let (glyph, tone, status) = status_mark(item);
        let attention = if item.provider.as_str() == "gitlab" {
            gitlab_attention_label(item.attention_reason.as_deref().unwrap_or_default())
        } else {
            String::new()
        };
        let source = if item.repo.is_empty() {
            minicode_app_client::rules::paths::project_name(&item.project_path).to_owned()
        } else {
            item.repo.clone()
        };
        let ink = status_ink(tone, theme);
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .text_step(PX_12)
            .text_color(theme.text_tertiary)
            .child(forge_mark(
                item.provider.as_str(),
                px(14.),
                theme.text_tertiary,
            ))
            .child(div().flex_none().child(kind_label(item)))
            .child(
                div()
                    .flex_none()
                    .font_features(minicode_ui::tabular_nums())
                    .child(item_ref(item)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .text_color(ink)
                    .child(Icon::new(status_glyph(glyph), px(14.), ink))
                    .child(status.label()),
            )
            .when(!attention.is_empty(), |row| {
                row.child(div().flex_none().text_color(theme.needs).child(attention))
            })
            .when(!source.is_empty(), |row| {
                row.child(div().min_w_0().truncate().child(source))
            })
    }

    pub(super) fn meta(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = self.item.clone();
        let details = self.details.data.clone().unwrap_or_default();
        let thread = self.thread.data.as_ref();
        let author = details.author.trim().to_owned();
        let extra = item
            .assignees
            .iter()
            .filter(|person| {
                author.is_empty() || !person.login.trim().eq_ignore_ascii_case(&author)
            })
            .cloned()
            .collect::<Vec<_>>();
        let assignment = !extra.is_empty() || item.assignees.is_empty();
        let decision = match details.review_decision.trim() {
            "" => thread
                .map(|thread| thread.review_decision.trim().to_owned())
                .unwrap_or_default(),
            own => own.to_owned(),
        };
        let (base, head) = self.branch_refs();
        let review = review_decision_label(&decision);
        let review_ink = match decision.to_uppercase().as_str() {
            "APPROVED" => theme.done,
            "CHANGES_REQUESTED" => theme.failed,
            _ => theme.text_tertiary,
        };
        let now = jiff::Timestamp::now().as_millisecond();
        let created = item
            .created_at
            .as_deref()
            .map(|at| format_relative_time(at, now))
            .unwrap_or_default();
        let updated = format_relative_time(&item.updated_at, now);
        let dot = || div().flex_none().child("·");
        let mut parts: Vec<AnyElement> = Vec::new();
        if !author.is_empty() {
            parts.push(self.named(&author, &details.author_avatar_url, theme));
        }
        if assignment {
            if !author.is_empty() {
                parts.push(dot().into_any_element());
            }
            if extra.is_empty() {
                parts.push(div().child(UNASSIGNED).into_any_element());
            } else {
                let people = extra
                    .iter()
                    .map(|person| self.named(&person.login, &person.avatar_url, theme))
                    .collect::<Vec<_>>();
                parts.push(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .overflow_hidden()
                        .children(people)
                        .into_any_element(),
                );
            }
        }
        for text in [
            (!created.is_empty()).then(|| format!("Created {created}")),
            (!updated.is_empty()).then(|| format!("Updated {updated}")),
        ]
        .into_iter()
        .flatten()
        {
            parts.push(dot().into_any_element());
            parts.push(div().flex_none().child(text).into_any_element());
        }
        if !base.is_empty() && !head.is_empty() {
            let copied = self.copied;
            let branch = head.clone();
            let hover = theme.fill_hover;
            let hover_ink = theme.text_secondary;
            parts.push(dot().into_any_element());
            parts.push(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.))
                    .child(Icon::new(
                        HugeIcon::GitCompare,
                        px(12.),
                        theme.text_tertiary,
                    ))
                    .child(div().min_w_0().truncate().child(format!("{base} ← {head}")))
                    .child(
                        div()
                            .id("copy-branch")
                            .named(
                                gpui::Role::Button,
                                if copied { "Copied" } else { "Copy branch name" },
                            )
                            .flex_none()
                            .rounded(RADIUS_DESKTOP.xs)
                            .p(px(2.))
                            .cursor_pointer()
                            .tooltip(minicode_ui::tooltip::tooltip(if copied {
                                "Copied"
                            } else {
                                "Copy branch name"
                            }))
                            .hover(move |button| button.bg(hover).text_color(hover_ink))
                            .reachable(minicode_outline(theme))
                            .on_click(cx.listener(move |detail, _, _, cx| {
                                detail.copy_branch(branch.clone(), cx)
                            }))
                            .child(Icon::new(
                                if copied {
                                    HugeIcon::Check
                                } else {
                                    HugeIcon::Copy
                                },
                                px(12.),
                                theme.text_faint,
                            )),
                    )
                    .into_any_element(),
            );
        }
        if !review.is_empty() {
            parts.push(dot().into_any_element());
            parts.push(
                div()
                    .text_color(review_ink)
                    .child(review)
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_step(PX_12)
            .text_color(theme.text_tertiary)
            .children(parts)
    }

    fn named(&self, name: &str, src: &str, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .child(self.person(name, src, 16., 9., theme))
            .child(div().min_w_0().truncate().child(name.to_owned()))
            .into_any_element()
    }
}

pub(super) fn body_look(theme: &Theme, cx: &App) -> Rc<MarkdownLook> {
    let mut look = MarkdownLook::minicode(theme, mono_family(cx));
    look.ink = theme.text_secondary;
    look.marker_ink = theme.text_secondary;
    look.paragraph.bottom = px(0.);
    look.list.top = px(8.);
    look.list.bottom = px(0.);
    Rc::new(look)
}

pub fn default_project(context: &DetailContext) -> String {
    context
        .projects
        .iter()
        .find(|project| same_project_path(&project.path, &context.cwd))
        .or_else(|| context.projects.first())
        .map_or_else(|| context.cwd.clone(), |project| project.path.clone())
}

pub fn comment_placeholder(reply: bool) -> String {
    let verb = if reply {
        "Write a reply"
    } else {
        "Leave a comment"
    };
    format!("{verb} (⌘↩)")
}
