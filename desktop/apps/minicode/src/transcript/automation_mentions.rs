use std::collections::HashSet;
use std::ops::Range;

use gpui::{
    App, Bounds, HighlightStyle, IntoElement, ParentElement, Pixels, Point, RenderOnce,
    SharedString, Styled, StyledText, TextGap, TextLayout, Window, canvas, div, point, px, size,
};
use minicode_app_client::rules::automation_mentions::{
    AutomationMention, MentionPart, automation_mention_parts,
};
use minicode_theme::Theme;
use minicode_ui::icon::{AUTOMATION_ICON, Glyph};
use minicode_ui::markdown::{MarkdownLook, TextLinkSpan, text_links};
use minicode_ui::text_selection::{Selection, selectable_text};

use super::OpenSessionAction;

const ICON: f32 = 13.;
const ICON_GAP: f32 = 2.;
const ICON_DROP_EM: f32 = 0.08;

pub struct Mentioned {
    pub display: String,
    pub mentions: Vec<(Range<usize>, AutomationMention)>,
}

pub fn mentioned(text: &str) -> Option<Mentioned> {
    let parts = automation_mention_parts(text);
    if !parts
        .iter()
        .any(|part| matches!(part, MentionPart::Automation(_)))
    {
        return None;
    }
    let mut display = String::new();
    let mut mentions = Vec::new();
    for part in parts {
        match part {
            MentionPart::Text(text) => display.push_str(&text),
            MentionPart::Automation(mention) => {
                let start = display.len();
                display.push_str(&mention.name);
                mentions.push((start..display.len(), mention));
            }
        }
    }
    Some(Mentioned { display, mentions })
}

fn mention_gaps(mentioned: &Mentioned) -> Vec<TextGap> {
    mentioned
        .mentions
        .iter()
        .map(|(range, _)| TextGap {
            at: range.start,
            width: px(ICON + ICON_GAP),
            opens: true,
        })
        .collect()
}

fn mark_origin_unless_truncated(
    layout: &TextLayout,
    display: &str,
    at: usize,
) -> Option<Point<Pixels>> {
    if layout.text() != display {
        return None;
    }
    let name = layout.position_for_index(at)?;
    Some(point(name.x - px(ICON + ICON_GAP), name.y))
}

#[derive(IntoElement)]
pub struct MentionedText {
    pub id: SharedString,
    pub mentioned: Mentioned,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
    pub known: HashSet<String>,
    pub theme: Theme,
    pub open: Option<OpenSessionAction>,
    pub selection: Option<Selection>,
}

impl RenderOnce for MentionedText {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let MentionedText {
            id,
            mentioned,
            highlights,
            known,
            theme,
            open,
            selection,
        } = self;
        let lead = px(ICON + ICON_GAP);
        let live = |mention: &AutomationMention| known.contains(&mention.id);
        let faded_to_tertiary = 1. - theme.text_tertiary.a / theme.text.a;
        let colours = mentioned.mentions.iter().map(|(range, mention)| {
            (
                range.clone(),
                if live(mention) {
                    HighlightStyle {
                        color: Some(theme.needs),
                        ..HighlightStyle::default()
                    }
                } else {
                    HighlightStyle {
                        fade_out: Some(faded_to_tertiary),
                        ..HighlightStyle::default()
                    }
                },
            )
        });
        let mut text_style = window.text_style();
        text_style.color = theme.text;
        let styled = StyledText::new(mentioned.display.clone())
            .with_default_highlights(&text_style, gpui::combine_highlights(highlights, colours))
            .with_gaps(mention_gaps(&mentioned));
        let layout = styled.layout().clone();
        let paint_layout = layout.clone();
        let marks: Vec<(usize, gpui::Hsla)> = mentioned
            .mentions
            .iter()
            .map(|(range, mention)| {
                (
                    range.start,
                    if live(mention) {
                        theme.needs
                    } else {
                        theme.text_tertiary
                    },
                )
            })
            .collect();
        let mark = SharedString::from(Glyph::Huge(AUTOMATION_ICON).path());
        let display = mentioned.display.clone();
        let text_size = window.text_style().font_size.to_pixels(window.rem_size());
        let body = div()
            .relative()
            .min_w_0()
            .child(selectable_text(
                selection.as_ref(),
                id.clone(),
                mentioned.display.clone().into(),
                styled,
            ))
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, cx| {
                        let line_height = paint_layout.line_height();
                        for (at, colour) in &marks {
                            let Some(origin) =
                                mark_origin_unless_truncated(&paint_layout, &display, *at)
                            else {
                                continue;
                            };
                            let top =
                                origin.y + (line_height - px(ICON)) / 2. + text_size * ICON_DROP_EM;
                            let bounds =
                                Bounds::new(point(origin.x, top), size(px(ICON), px(ICON)));
                            let _unpainted_mark_keeps_its_gap = window.paint_svg(
                                bounds,
                                mark.clone(),
                                None,
                                Default::default(),
                                *colour,
                                cx,
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .into_any_element();
        let Some(open) = open else {
            return body;
        };
        let spans: Vec<TextLinkSpan> = mentioned
            .mentions
            .iter()
            .filter(|(_, mention)| live(mention))
            .map(|(range, mention)| TextLinkSpan {
                range: range.clone(),
                label: format!("Open {}", mention.name),
                target: mention.id.clone(),
                leading: lead,
            })
            .collect();
        if spans.is_empty() {
            return body;
        }
        let mut look = MarkdownLook::minicode(&theme, window.text_style().font().family);
        look.link = theme.needs;
        look.link_underline = false;
        text_links(
            SharedString::from(format!("{id}-mentions")),
            body,
            layout,
            spans,
            &look,
            window,
            move |target, window, cx| {
                cx.stop_propagation();
                open(target, window, cx);
            },
        )
    }
}

#[cfg(test)]
#[path = "automation_mentions/tests.rs"]
mod tests;
