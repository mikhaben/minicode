use super::*;
use std::rc::Rc;

use crate::text_selection::{Selection, selectable_text};

#[derive(Clone)]
pub enum LinkTextLook {
    Minicode(Rc<Theme>),
    MiniBot {
        look: Rc<MarkdownLook>,
        selection: Selection,
        references: Rc<ReplyLinks>,
    },
}

#[derive(IntoElement)]
pub struct LinkedText {
    pub id: SharedString,
    pub message: UserMessageLink,
    pub metadata: std::collections::HashMap<String, Option<LinkMeta>>,
    pub look: LinkTextLook,
    pub open: OpenLink,
    pub marks: Option<FindMarks>,
    pub highlights: [Vec<(std::ops::Range<usize>, gpui::HighlightStyle)>; 2],
}

impl RenderOnce for LinkedText {
    fn render(mut self, window: &mut Window, _: &mut App) -> impl IntoElement {
        if matches!(self.look, LinkTextLook::MiniBot { .. }) {
            return linked_text(self, window);
        }
        let source = format!(
            "{}{}{}",
            self.message.before, self.message.link.url, self.message.after
        );
        let selected = parse_user_message_links(&source)
            .into_iter()
            .find_map(|(range, link)| {
                self.metadata
                    .get(&link.url)
                    .and_then(Option::as_ref)
                    .and_then(|meta| meta.github.clone())
                    .map(|github| (range, link, github))
            });
        if let Some((range, link, github)) = selected {
            let after_at = self.message.before.len() + self.message.link.url.len();
            let highlights: Vec<_> =
                self.highlights[0]
                    .iter()
                    .cloned()
                    .chain(self.highlights[1].iter().map(|(range, style)| {
                        (range.start + after_at..range.end + after_at, *style)
                    }))
                    .collect();
            let inside = |piece: std::ops::Range<usize>| {
                highlights
                    .iter()
                    .filter_map(|(range, style)| {
                        let start = range.start.max(piece.start);
                        let end = range.end.min(piece.end);
                        (start < end).then(|| (start - piece.start..end - piece.start, *style))
                    })
                    .collect()
            };
            self.highlights = [inside(0..range.start), inside(range.end..source.len())];
            self.message = UserMessageLink {
                link,
                before: source[..range.start].into(),
                after: source[range.end..].into(),
            };
            let meta = self
                .metadata
                .get_mut(&self.message.link.url)
                .and_then(Option::as_mut)
                .expect("selected work-item metadata");
            meta.github = None;
            meta.title = Some(self.message.link.display_url.clone());
            let [before_marks, after_marks] = &self.highlights;
            let before = self.message.before.as_str();
            let after = self.message.after.as_str();
            let lead = before.rfind('\n').map_or(0, |at| at + 1);
            let trail = after.find('\n').unwrap_or(after.len());
            return div()
                .flex()
                .flex_col()
                .min_w_0()
                .children(
                    (lead > 0).then(|| linked_piece(before, before_marks, 0..lead - 1, &self)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .min_w_0()
                        .child(linked_piece(
                            before,
                            before_marks,
                            lead..before.len(),
                            &self,
                        ))
                        .child(github)
                        .child(linked_piece(after, after_marks, 0..trail, &self)),
                )
                .children(
                    (trail < after.len())
                        .then(|| linked_piece(after, after_marks, trail + 1..after.len(), &self)),
                )
                .into_any_element();
        }
        linked_text(self, window)
    }
}

fn linked_piece(
    text: &str,
    highlights: &[(std::ops::Range<usize>, gpui::HighlightStyle)],
    piece: std::ops::Range<usize>,
    parent: &LinkedText,
) -> AnyElement {
    let slice = &text[piece.clone()];
    let Some(message) = parse_user_message_link(slice) else {
        return text_piece(text, highlights, piece).into_any_element();
    };
    let local = |range: std::ops::Range<usize>| {
        highlights
            .iter()
            .filter_map(|(span, style)| {
                let start = span.start.max(piece.start + range.start);
                let end = span.end.min(piece.start + range.end);
                (start < end).then(|| {
                    (
                        start - (piece.start + range.start)..end - (piece.start + range.start),
                        *style,
                    )
                })
            })
            .collect()
    };
    let after_at = slice.len() - message.after.len();
    let highlights = [local(0..message.before.len()), local(after_at..slice.len())];
    LinkedText {
        id: format!("{}-tail-{}", parent.id, piece.start).into(),
        message,
        metadata: parent.metadata.clone(),
        look: parent.look.clone(),
        open: parent.open.clone(),
        marks: parent.marks.clone(),
        highlights,
    }
    .into_any_element()
}

fn text_piece(
    text: &str,
    highlights: &[(std::ops::Range<usize>, gpui::HighlightStyle)],
    piece: std::ops::Range<usize>,
) -> StyledText {
    let inside = highlights
        .iter()
        .filter_map(|(range, style)| {
            let start = range.start.max(piece.start);
            let end = range.end.min(piece.end);
            (start < end).then(|| (start - piece.start..end - piece.start, *style))
        })
        .collect::<Vec<_>>();
    StyledText::new(text[piece].to_owned()).with_highlights(inside)
}

fn linked_text(linked: LinkedText, window: &Window) -> AnyElement {
    let LinkedText {
        id,
        message,
        metadata,
        look,
        open,
        marks,
        highlights: [before, after],
    } = linked;
    let (look, selection, references) = match look {
        LinkTextLook::Minicode(theme) => (
            Rc::new(MarkdownLook::minicode(
                &theme,
                window.text_style().font().family,
            )),
            None,
            None,
        ),
        LinkTextLook::MiniBot {
            look,
            selection,
            references,
        } => (look, Some(selection), Some(references)),
    };
    let original = format!("{}{}{}", message.before, message.link.url, message.after);
    let after_at = message.before.len() + message.link.url.len();
    let highlights: Vec<_> = before
        .into_iter()
        .chain(
            after
                .into_iter()
                .map(|(range, style)| (range.start + after_at..range.end + after_at, style)),
        )
        .collect();
    let mut content = String::new();
    let mut tokens = Vec::new();
    let mut gaps = Vec::new();
    let mut spans = Vec::new();
    let mut icons = Vec::new();
    let mut cursor = 0;
    let lead = px(LINK_MARGIN + ICON + ICON_GAP);
    for (range, link) in parse_user_message_links(&original) {
        append_text(
            &original,
            cursor..range.start,
            &highlights,
            &mut content,
            &mut tokens,
        );
        let meta = metadata.get(&link.url).and_then(Option::as_ref);
        let item = references
            .as_ref()
            .and_then(|_| minicode_display::github::parse_github_work_item_url(&link.url));
        let item_label = item.as_ref().map(|item| {
            format!(
                "{} #{}",
                if item.kind == WorkItemKind::Pr {
                    "PR"
                } else {
                    "Issue"
                },
                item.number
            )
        });
        let title = item_label
            .as_deref()
            .or_else(|| {
                meta.and_then(|meta| meta.title.as_deref())
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
            })
            .unwrap_or(&link.host);
        let at = content.len();
        content.push_str(title);
        let shown = at..content.len();
        tokens.push((
            shown.clone(),
            gpui::HighlightStyle {
                color: Some(look.link),
                font_weight: Some(FontWeight::MEDIUM),
                underline: look.link_underline.then_some(gpui::UnderlineStyle {
                    thickness: px(1.),
                    color: Some(look.link),
                    wavy: false,
                }),
                ..Default::default()
            },
        ));
        gaps.push(TextGap {
            at,
            width: lead,
            opens: true,
        });
        gaps.push(TextGap {
            at: shown.end,
            width: px(LINK_MARGIN),
            opens: false,
        });
        if item.is_none() {
            icons.push((
                at,
                crate::website_icons::for_host(&link.host),
                meta.and_then(|meta| meta.favicon.clone()),
            ));
        }
        spans.push(TextLinkSpan {
            range: shown,
            label: format!("Open {title}"),
            target: link.url,
            leading: lead,
        });
        cursor = range.end;
    }
    append_text(
        &original,
        cursor..original.len(),
        &highlights,
        &mut content,
        &mut tokens,
    );
    let found = marks
        .map(|marks| marks.colored(&content))
        .unwrap_or_default()
        .into_iter()
        .map(|(range, color)| {
            (
                range,
                gpui::HighlightStyle {
                    background_color: Some(color),
                    ..Default::default()
                },
            )
        });
    let mut text_style = window.text_style();
    text_style.color = look.ink;
    let content = SharedString::from(content);
    let display = content.clone();
    let styled = StyledText::new(content)
        .with_default_highlights(&text_style, gpui::combine_highlights(tokens, found))
        .with_gaps(gaps);
    let layout = styled.layout().clone();
    let link_layout = layout.clone();
    let globe = SharedString::from(Glyph::Huge(HugeIcon::Globe).path());
    let selector = format!("{id}-link");
    let ink = look.ink;
    let link_ink = look.link;
    let row = div()
        .relative()
        .min_w_0()
        .debug_selector(move || selector.clone())
        .child(selectable_text(
            selection.as_ref(),
            id.clone(),
            display.clone(),
            styled,
        ))
        .child(
            canvas(
                |_, _, _| (),
                move |_, _, window, cx| {
                    for (at, mark, favicon) in &icons {
                        let Some(origin) = link_label_origin(&layout, &display, *at) else {
                            continue;
                        };
                        let top = origin.y + (layout.line_height() - px(ICON)) / 2.;
                        let bounds = Bounds::new(
                            point(origin.x - px(ICON + ICON_GAP), top),
                            size(px(ICON), px(ICON)),
                        );
                        let _unpainted_icon_keeps_its_gap = if let Some(mark) = mark {
                            window.paint_svg(
                                bounds,
                                (*mark).into(),
                                None,
                                Default::default(),
                                ink,
                                cx,
                            )
                        } else if let Some(image) = favicon {
                            window.paint_image(
                                bounds,
                                bounds,
                                Corners::all(px(ICON_RADIUS)),
                                image.clone(),
                                0,
                                false,
                            )
                        } else {
                            window.paint_svg(
                                bounds,
                                globe.clone(),
                                None,
                                Default::default(),
                                link_ink,
                                cx,
                            )
                        };
                    }
                },
            )
            .absolute()
            .size_full(),
        )
        .into_any_element();
    crate::markdown::web_text_links(
        id,
        row,
        link_layout,
        spans,
        &look,
        references.map(|refs| -> Rc<dyn crate::markdown::LinkReferences> { refs }),
        window,
        move |url, window, cx| {
            cx.stop_propagation();
            open(url, window, cx);
        },
    )
}

pub fn link_label_origin(
    layout: &gpui::TextLayout,
    text: &str,
    at: usize,
) -> Option<gpui::Point<gpui::Pixels>> {
    let next = at + text[at..].chars().next()?.len_utf8();
    let line_start = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let line = layout.line_layout_for_index(at)?;
    let advance = line.unwrapped_layout.x_for_index(next - line_start)
        - line.unwrapped_layout.x_for_index(at - line_start);
    let mut origin = layout.position_for_index(next)?;
    origin.x -= advance;
    Some(origin)
}

fn append_text(
    source: &str,
    piece: std::ops::Range<usize>,
    highlights: &[(std::ops::Range<usize>, gpui::HighlightStyle)],
    content: &mut String,
    tokens: &mut Vec<(std::ops::Range<usize>, gpui::HighlightStyle)>,
) {
    let offset = content.len();
    for (range, style) in highlights {
        let start = range.start.max(piece.start);
        let end = range.end.min(piece.end);
        if start < end {
            tokens.push((
                start - piece.start + offset..end - piece.start + offset,
                *style,
            ));
        }
    }
    content.push_str(&source[piece]);
}
