use std::sync::Arc;

use crate::a11y::Named;
use crate::focus::{ButtonFocus, TracksButton, minicode_outline};
use crate::icon::{Glyph, HugeIcon};
use crate::markdown::{FindMarks, MarkdownLook, TextLinkSpan};
use crate::popover::{Align, Anchor, AnchorSlot, PopoverOptions, Side};
use crate::type_scale::{PX_10, PX_11, PX_13, TypeScaled};
use gpui::{
    AnyElement, App, Bounds, Context, Corners, Entity, FontWeight, ImageFormat, IntoElement,
    ParentElement, Render, RenderImage, SharedString, Styled, StyledText, Task, TextGap, Window,
    canvas, div, point, prelude::*, px, size,
};
use minicode_connection::machines::{MachineId, Machines};
use minicode_protocol::inbox::{
    InboxDetails, InboxDetailsParams, InboxItem, InboxItemGet, InboxItemParams, ItemDetails,
    ItemRef, WorkItemKind as InboxKind,
};
use minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};
use minicode_theme::{RADIUS_DESKTOP, Theme};

#[path = "link_status.rs"]
mod status;
#[cfg(feature = "testing")]
pub use status::{
    RUNNING_REFRESH, STATUS_READS_AT_ONCE, StatusRead, request_status, work_item_status,
};
pub use status::{ReplyLinks, StatusReads};
#[cfg(feature = "testing")]
pub use text::link_label_origin;

pub const ICON: f32 = 14.;
const ICON_GAP: f32 = 4.;
const LINK_MARGIN: f32 = 2.;
const ICON_RADIUS: f32 = 2.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserLink {
    pub url: String,
    pub host: String,
    pub display_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserMessageLink {
    pub link: UserLink,
    pub before: String,
    pub after: String,
}

#[derive(Clone, Default)]
pub struct LinkMeta {
    pub title: Option<String>,
    pub favicon: Option<Arc<RenderImage>>,
    pub github: Option<Entity<GithubPreview>>,
}

enum GithubRead {
    Unread,
    Loading,
    Ready {
        item: Option<Box<InboxItem>>,
        details: Option<ItemDetails>,
    },
    Unavailable,
}

pub struct GithubPreview {
    linked: LinkedWorkItem,
    cwd: String,
    machine: (Entity<Machines>, MachineId),
    read: GithubRead,
    hovered: bool,
    dismissed: bool,
    focus: ButtonFocus,
    focused: bool,
    anchor: AnchorSlot,
    status: Option<crate::markdown::LinkStatus>,
    status_read: status::StatusRead,
    reads: StatusReads,
    _read: Option<Task<()>>,
    _refresh: Option<Task<()>>,
    _opening: Option<Task<()>>,
    _closing: Option<Task<()>>,
}

impl GithubPreview {
    pub fn new(
        linked: LinkedWorkItem,
        cwd: String,
        machine: impl Into<(Entity<Machines>, MachineId)>,
        reads: StatusReads,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            linked,
            cwd,
            machine: machine.into(),
            read: GithubRead::Unread,
            hovered: false,
            dismissed: false,
            focus: ButtonFocus::new(cx),
            focused: false,
            anchor: AnchorSlot::default(),
            status: None,
            status_read: status::StatusRead::Unread,
            reads,
            _read: None,
            _refresh: None,
            _opening: None,
            _closing: None,
        }
    }

    #[cfg(feature = "testing")]
    pub fn test_focus(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    #[cfg(feature = "testing")]
    pub fn test_hovered(&self) -> bool {
        self.hovered
    }

    #[cfg(feature = "testing")]
    pub fn test_url(&self) -> &str {
        &self.linked.url
    }

    #[cfg(feature = "testing")]
    pub fn test_status_read(&self) -> status::StatusRead {
        self.status_read
    }

    #[cfg(feature = "testing")]
    pub fn test_refreshing(&self) -> bool {
        self._refresh.is_some()
    }

    #[cfg(feature = "testing")]
    pub fn test_set_status(&mut self, status: Option<crate::markdown::LinkStatus>) {
        self.status = status;
        self.status_read = status::StatusRead::Settled;
    }

    #[cfg(feature = "testing")]
    pub fn test_settle_status(
        &mut self,
        status: Option<crate::markdown::LinkStatus>,
        cx: &mut Context<Self>,
    ) {
        self.settle_status(Some(status), cx);
    }

    fn request<M: minicode_protocol::Method>(
        &self,
        params: M::Params,
        cx: &App,
    ) -> Task<Result<M::Result, minicode_connection::link::CommandError>> {
        self.machine
            .0
            .read(cx)
            .request::<M>(&self.machine.1, params, cx)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.read, GithubRead::Unread) {
            return;
        }
        self.read = GithubRead::Loading;
        let item_ref = ItemRef {
            cwd: Some(self.cwd.clone()),
            repo: Some(self.linked.repo.clone()),
            kind: Some(if self.linked.kind == WorkItemKind::Pr {
                InboxKind::Pr
            } else {
                InboxKind::Issue
            }),
            number: Some(self.linked.number),
        };
        let provider = minicode_protocol::common::ForgeId::new("github");
        let item = self.request::<InboxItemGet>(
            InboxItemParams {
                provider,
                item: item_ref.clone(),
                force: None,
            },
            cx,
        );
        let details = self.request::<InboxDetails>(
            InboxDetailsParams {
                provider,
                item: item_ref,
                max_age_ms: None,
            },
            cx,
        );
        self._read = Some(cx.spawn(async move |preview, cx| {
            let (item, details) = (item.await.ok().map(Box::new), details.await.ok());
            let _ = preview.update(cx, |preview, cx| {
                preview.read = if item.is_some() || details.is_some() {
                    GithubRead::Ready { item, details }
                } else {
                    GithubRead::Unavailable
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn hover(&mut self, over: bool, cx: &mut Context<Self>) {
        if over {
            self._closing = None;
            self.dismissed = false;
            if !self.hovered && self._opening.is_none() {
                self._opening = Some(cx.spawn(async move |preview, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(220))
                        .await;
                    let _ = preview.update(cx, |preview, cx| {
                        preview.hovered = true;
                        preview.load(cx);
                        cx.notify();
                    });
                }));
            }
        } else {
            self._opening = None;
            self._closing = Some(cx.spawn(async move |preview, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let _ = preview.update(cx, |preview, cx| {
                    preview.hovered = false;
                    cx.notify();
                });
            }));
        }
    }

    fn card(&self, theme: &Theme) -> AnyElement {
        let (item, details) = match &self.read {
            GithubRead::Ready { item, details } => (item.as_ref(), details.as_ref()),
            _ => (None, None),
        };
        let pr = self.linked.kind == WorkItemKind::Pr;
        let tone = if pr { theme.command } else { theme.done };
        let selector = match self.read {
            GithubRead::Ready { .. } => "github-work-item-ready",
            GithubRead::Unavailable => "github-work-item-unavailable",
            _ => "github-work-item-loading",
        };
        let title = item.map(|item| item.title.clone()).unwrap_or_else(|| {
            format!(
                "{} #{}",
                if pr { "Pull request" } else { "Issue" },
                self.linked.number
            )
        });
        div()
            .debug_selector(move || selector.into())
            .text_color(theme.text)
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_step(PX_11)
                    .text_color(theme.text_tertiary)
                    .child(crate::icon::Icon::new(
                        if pr {
                            HugeIcon::GitPullRequest
                        } else {
                            HugeIcon::CircleDot
                        },
                        px(16.),
                        tone,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.linked.repo.clone()),
                    )
                    .child(format!("#{}", self.linked.number))
                    .children(item.map(|item| {
                        div()
                            .rounded_full()
                            .bg(theme.fill_hover)
                            .px(px(8.))
                            .text_color(tone)
                            .child(item.state.clone())
                    })),
            )
            .child(
                div()
                    .mt(px(8.))
                    .max_h(px(36.))
                    .overflow_hidden()
                    .text_step(PX_13)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(
                details
                    .filter(|details| !details.body.trim().is_empty())
                    .map(|details| {
                        let summary =
                            minicode_app_client::rules::notes::unwrap_markdown(&details.body)
                                .split_whitespace()
                                .collect::<Vec<_>>()
                                .join(" ");
                        div()
                            .mt(px(6.))
                            .max_h(px(48.))
                            .overflow_hidden()
                            .text_step(PX_11)
                            .line_height(px(16.))
                            .text_color(theme.text_tertiary)
                            .child(summary)
                    }),
            )
            .when(
                matches!(self.read, GithubRead::Unread | GithubRead::Loading),
                |card| {
                    card.child(
                        div()
                            .mt(px(6.))
                            .text_step(PX_11)
                            .text_color(theme.text_tertiary)
                            .child("Loading details..."),
                    )
                },
            )
            .when(matches!(self.read, GithubRead::Unavailable), |card| {
                card.child(
                    div()
                        .mt(px(6.))
                        .text_step(PX_11)
                        .text_color(theme.text_tertiary)
                        .child("Details aren't available here. Open the link on GitHub."),
                )
            })
            .children(
                details
                    .filter(|details| !details.author.is_empty())
                    .map(|details| {
                        div()
                            .mt(px(10.))
                            .text_step(PX_10)
                            .text_color(theme.text_tertiary)
                            .child(details.author.clone())
                    }),
            )
            .children(
                details
                    .filter(|details| {
                        pr && !details.base_ref_name.is_empty() && !details.head_ref_name.is_empty()
                    })
                    .map(|details| {
                        div()
                            .mt(px(8.))
                            .rounded(RADIUS_DESKTOP.sm)
                            .bg(theme.fill_subtle)
                            .px(px(8.))
                            .py(px(6.))
                            .text_step(PX_10)
                            .text_color(theme.text_tertiary)
                            .child(format!(
                                "{} ← {}",
                                details.base_ref_name, details.head_ref_name
                            ))
                    }),
            )
            .children(item.map(|item| {
                div()
                    .mt(px(10.))
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .text_step(PX_10)
                    .text_color(theme.text_tertiary)
                    .children(item.labels.iter().take(3).map(|label| {
                        div()
                            .rounded_full()
                            .border_1()
                            .border_color(theme.stroke_control)
                            .bg(theme.fill_subtle)
                            .px(px(6.))
                            .child(label.name.clone())
                    }))
                    .when(item.labels.len() > 3, |row| {
                        row.child(format!("+{}", item.labels.len() - 3))
                    })
                    .children(
                        item.assignees
                            .iter()
                            .take(3)
                            .map(|person| div().child(person.login.clone())),
                    )
                    .when(item.assignees.len() > 3, |row| {
                        row.child(format!("+{}", item.assignees.len() - 3))
                    })
            }))
            .into_any_element()
    }
}

impl Render for GithubPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *crate::theme(cx);
        let focused = self.focus.is_focused(window);
        if self.focused && !focused {
            self.hovered = false;
            self._opening = None;
            self._closing = None;
        }
        self.focused = focused;
        if !focused && !self.hovered {
            self.dismissed = false;
        }
        let shown = (focused || self.hovered) && !self.dismissed;
        if shown && matches!(self.read, GithubRead::Unread) {
            let preview = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = preview.update(cx, |preview, cx| preview.load(cx));
            });
        }
        let pr = self.linked.kind == WorkItemKind::Pr;
        let color = if pr { theme.command } else { theme.done };
        let ring = minicode_outline(&theme);
        let close = cx.weak_entity();
        let popover = shown.then(|| {
            crate::menu::picker::picker_popover(
                "github-work-item-popover",
                Anchor::Slot(self.anchor.clone()),
            )
            .options(PopoverOptions {
                width: Some(px(360.)),
                side: Side::Top,
                align: Align::Start,
                gap: px(6.),
                ..Default::default()
            })
            .on_dismiss(move |_, _, cx| {
                let _ = close.update(cx, |preview, cx| {
                    preview.dismissed = true;
                    cx.notify();
                });
            })
            .child(
                crate::menu::picker::picker_card()
                    .id("github-work-item-details")
                    .named(gpui::Role::Tooltip, "GitHub work item")
                    .on_hover(
                        cx.listener(|preview, hovered: &bool, _, cx| preview.hover(*hovered, cx)),
                    )
                    .child(self.card(&theme)),
            )
        });
        div()
            .id("github-work-item-chip")
            .debug_selector(|| "github-work-item-chip".into())
            .named(
                gpui::Role::Link,
                format!(
                    "Open {} #{} in {}",
                    if pr { "pull request" } else { "issue" },
                    self.linked.number,
                    self.linked.repo
                ),
            )
            .track_button(&self.focus)
            .focus_visible(move |style| style.outline(ring.width, ring.offset, ring.color))
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded(RADIUS_DESKTOP.sm)
            .px(px(6.))
            .h(px(20.))
            .bg(color.opacity(0.1))
            .text_color(color)
            .text_step(PX_11)
            .cursor_pointer()
            .on_hover(cx.listener(|preview, hovered: &bool, _, cx| preview.hover(*hovered, cx)))
            .on_key_down(
                cx.listener(move |preview, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" && shown {
                        preview.dismissed = true;
                        cx.notify();
                        cx.stop_propagation();
                    }
                }),
            )
            .on_click(cx.listener(|preview, _, _, cx| {
                preview.dismissed = true;
                preview.hovered = false;
                preview._opening = None;
                preview._closing = None;
                cx.notify();
                cx.stop_propagation();
                cx.open_url(&preview.linked.url);
            }))
            .child(crate::icon::Icon::new(
                if pr {
                    HugeIcon::GitPullRequest
                } else {
                    HugeIcon::CircleDot
                },
                px(14.),
                color,
            ))
            .child(format!(
                "{} #{}",
                if pr { "PR" } else { "Issue" },
                self.linked.number
            ))
            .child(self.anchor.probe())
            .children(popover)
    }
}

fn trim_url_punctuation(value: &str) -> &str {
    let mut end = value.trim_end_matches(['.', ',', '!', ';', ':']).len();
    for (opening, closing) in [('(', ')'), ('[', ']'), ('{', '}')] {
        while value[..end].ends_with(closing)
            && value[..end].matches(closing).count() > value[..end].matches(opening).count()
        {
            end -= closing.len_utf8();
            end = value[..end]
                .trim_end_matches(['.', ',', '!', ';', ':'])
                .len();
        }
    }
    &value[..end]
}

pub fn parse_http_url(value: &str) -> Option<UserLink> {
    let (scheme, rest) = value.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, suffix) = rest.split_at(authority_end);
    if authority.contains('@') {
        return None;
    }
    let hostname = match authority.strip_prefix('[') {
        Some(bracketed) => &authority[..bracketed.find(']')? + 2],
        None => authority.split(':').next().unwrap_or_default(),
    };
    let host = hostname.trim_end_matches('.').to_lowercase();
    if host.is_empty() {
        return None;
    }
    let display_host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
    let path = if suffix.is_empty() { "/" } else { suffix };
    let shown_suffix = if path == "/" { "" } else { path };
    Some(UserLink {
        url: format!("{scheme}://{}{path}", authority.to_lowercase()),
        display_url: format!("{display_host}{shown_suffix}"),
        host: display_host,
    })
}

pub fn parse_user_message_link(text: &str) -> Option<UserMessageLink> {
    let (range, link) = parse_user_message_links(text).into_iter().next()?;
    Some(UserMessageLink {
        link,
        before: text[..range.start].to_owned(),
        after: text[range.end..].to_owned(),
    })
}

pub fn parse_user_message_links(text: &str) -> Vec<(std::ops::Range<usize>, UserLink)> {
    let lower = text.to_ascii_lowercase();
    let mut links = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = [
        lower[cursor..].find("http://"),
        lower[cursor..].find("https://"),
    ]
    .into_iter()
    .flatten()
    .min()
    {
        let start = cursor + offset;
        let tail = &text[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
            .unwrap_or(tail.len());
        let value = trim_url_punctuation(&tail[..end]);
        if let Some(link) = parse_http_url(value) {
            links.push((start..start + value.len(), link));
        }
        cursor = start + end;
    }
    links
}

fn base64_value(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some(u32::from(byte - b'A')),
        b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let symbols: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace() && *byte != b'=')
        .collect();
    let mut bytes = Vec::with_capacity(symbols.len() * 3 / 4);
    for chunk in symbols.chunks(4) {
        let mut word = 0u32;
        for (index, symbol) in chunk.iter().enumerate() {
            word |= base64_value(*symbol)? << (18 - 6 * index);
        }
        let kept = match chunk.len() {
            4 => 3,
            3 => 2,
            2 => 1,
            _ => return None,
        };
        bytes.extend_from_slice(&word.to_be_bytes()[1..1 + kept]);
    }
    Some(bytes)
}

pub fn favicon_image(data_url: &str) -> Option<(ImageFormat, Vec<u8>)> {
    let rest = data_url.strip_prefix("data:")?;
    let (header, payload) = rest.split_once(',')?;
    let mime = header.strip_suffix(";base64")?;
    let format = ImageFormat::from_mime_type(mime)?;
    Some((format, decode_base64(payload)?))
}

pub fn decode_favicon(data_url: &str, cx: &App) -> Option<Arc<RenderImage>> {
    let (format, bytes) = favicon_image(data_url)?;
    crate::photos::decoded_image(
        minicode_app_client::rules::blobs::Blob {
            name: "Favicon".into(),
            mime_type: format.mime_type().into(),
            size: bytes.len() as u64,
            bytes,
        },
        cx.svg_renderer(),
    )
    .map(|decoded| decoded.image)
    .ok()
}

pub type OpenLink = std::rc::Rc<dyn Fn(&str, &mut Window, &mut App)>;

mod text;
pub use text::{LinkTextLook, LinkedText};
