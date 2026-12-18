use std::ops::Range;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::{Align, Block, Inline, InlineImage, InlineStyle, ListItem};

pub fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
}

type Spanned<'a> = (Event<'a>, Range<usize>);

pub fn parse_blocks(text: &str) -> Vec<(Range<usize>, Block)> {
    parse_blocks_with(text, false)
}

pub fn parse_blocks_with(text: &str, hard_breaks: bool) -> Vec<(Range<usize>, Block)> {
    let events: Vec<Spanned> = Parser::new_ext(text, options())
        .into_offset_iter()
        .map(|(event, range)| match event {
            Event::SoftBreak if hard_breaks => (Event::HardBreak, range),
            event => (event, range),
        })
        .collect();
    let mut tops = Vec::new();
    let mut at = 0;
    while at < events.len() {
        let end = top_level_end(&events, at);
        let range = events[at].1.clone();
        let mut builder = Builder {
            source: text,
            events: &events[at..end],
            at: 0,
        };
        tops.extend(
            builder
                .blocks(None)
                .into_iter()
                .map(|block| (range.clone(), block)),
        );
        at = end;
    }
    tops
}

fn top_level_end(events: &[Spanned], start: usize) -> usize {
    let mut depth = 0usize;
    for (offset, (event, _)) in events[start..].iter().enumerate() {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return start + offset + 1;
        }
    }
    events.len()
}

struct Builder<'s, 'e> {
    source: &'s str,
    events: &'e [Spanned<'s>],
    at: usize,
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn align(alignment: &Alignment) -> Align {
    match alignment {
        Alignment::None => Align::None,
        Alignment::Left => Align::Left,
        Alignment::Center => Align::Center,
        Alignment::Right => Align::Right,
    }
}

pub(crate) fn fence_closed(block: &str) -> bool {
    let mut lines = block.trim_end_matches(['\n', '\r']).lines();
    let Some(opening) = lines.next().map(str::trim_start) else {
        return false;
    };
    let Some(fence) = opening.chars().next().filter(|c| *c == '`' || *c == '~') else {
        return false;
    };
    let length = opening.chars().take_while(|c| *c == fence).count();
    lines.next_back().is_some_and(|last| {
        let last = last.trim();
        last.chars().count() >= length && last.chars().all(|c| c == fence)
    })
}

fn push_inline(inlines: &mut Vec<Inline>, text: &str, style: InlineStyle, link: &Option<String>) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = inlines.last_mut()
        && last.style == style
        && last.link == *link
        && last.image.is_none()
    {
        last.text.push_str(text);
        return;
    }
    inlines.push(Inline {
        text: text.to_owned(),
        style,
        link: link.clone(),
        image: None,
    });
}

impl<'s> Builder<'s, '_> {
    fn next(&mut self) -> Option<&Spanned<'s>> {
        let event = self.events.get(self.at);
        self.at += 1;
        event
    }

    fn peek(&self) -> Option<&Event<'s>> {
        self.events.get(self.at).map(|(event, _)| event)
    }

    fn at_end(&self, until: Option<TagEnd>) -> bool {
        match (self.peek(), until) {
            (None, _) => true,
            (Some(Event::End(end)), Some(until)) => *end == until,
            _ => false,
        }
    }

    fn blocks(&mut self, until: Option<TagEnd>) -> Vec<Block> {
        let mut blocks = Vec::new();
        let mut loose: Vec<Inline> = Vec::new();
        while !self.at_end(until) {
            if is_inline_event(self.peek()) {
                self.inline_event(&mut loose, InlineStyle::default(), &None);
                continue;
            }
            if !loose.is_empty() {
                blocks.push(Block::Paragraph(std::mem::take(&mut loose)));
            }
            if let Some(block) = self.block() {
                blocks.push(block);
            }
        }
        if !loose.is_empty() {
            blocks.push(Block::Paragraph(loose));
        }
        self.next();
        blocks
    }

    fn block(&mut self) -> Option<Block> {
        let (event, range) = self.next()?.clone();
        let tag = match event {
            Event::Start(tag) => tag,
            Event::Rule => return Some(Block::Rule),
            Event::Html(html) => {
                return Some(
                    match crate::images::html_images(&html, InlineStyle::default(), &None) {
                        Some(inlines) => Block::Paragraph(inlines),
                        None => Block::Html(html.to_string()),
                    },
                );
            }
            Event::DisplayMath(math) => return Some(Block::Math(math.to_string())),
            _ => return None,
        };
        Some(match tag {
            Tag::Paragraph => match self.events.get(self.at..self.at + 2) {
                Some(
                    [
                        (Event::DisplayMath(math), _),
                        (Event::End(TagEnd::Paragraph), _),
                    ],
                ) => {
                    let math = math.to_string();
                    self.at += 2;
                    Block::Math(math)
                }
                _ => Block::Paragraph(self.inlines(TagEnd::Paragraph)),
            },
            Tag::Heading { level, .. } => Block::Heading {
                level: heading_level(level),
                inlines: self.inlines(TagEnd::Heading(level)),
            },
            Tag::BlockQuote(kind) => Block::Quote(self.blocks(Some(TagEnd::BlockQuote(kind)))),
            Tag::CodeBlock(kind) => {
                let (language, meta) = match &kind {
                    CodeBlockKind::Fenced(info) => {
                        let info = info.trim();
                        let (word, meta) =
                            info.split_once(char::is_whitespace).unwrap_or((info, ""));
                        (
                            Some(word)
                                .filter(|word| !word.is_empty())
                                .map(str::to_owned),
                            meta.trim().to_owned(),
                        )
                    }
                    CodeBlockKind::Indented => (None, String::new()),
                };
                let closed = match kind {
                    CodeBlockKind::Fenced(_) => fence_closed(&self.source[range.clone()]),
                    CodeBlockKind::Indented => true,
                };
                let mut code = String::new();
                while let Some((event, _)) = self.next() {
                    match event {
                        Event::Text(text) => code.push_str(text),
                        Event::End(TagEnd::CodeBlock) => break,
                        _ => {}
                    }
                }
                Block::Code {
                    language,
                    meta,
                    code,
                    closed,
                }
            }
            Tag::HtmlBlock => {
                let mut html = String::new();
                while let Some((event, _)) = self.next() {
                    match event {
                        Event::Html(text) | Event::Text(text) => html.push_str(text),
                        Event::End(TagEnd::HtmlBlock) => break,
                        _ => {}
                    }
                }
                match crate::images::html_images(&html, InlineStyle::default(), &None) {
                    Some(inlines) => Block::Paragraph(inlines),
                    None => Block::Html(html),
                }
            }
            Tag::List(start) => {
                let ordered = start.is_some();
                let mut items = Vec::new();
                while let Some(Event::Start(Tag::Item)) = self.peek() {
                    self.next();
                    let checked = match self.peek() {
                        Some(Event::TaskListMarker(checked)) => {
                            let checked = *checked;
                            self.next();
                            Some(checked)
                        }
                        _ => None,
                    };
                    items.push(ListItem {
                        checked,
                        blocks: self.blocks(Some(TagEnd::Item)),
                    });
                }
                self.next();
                Block::List {
                    start: if ordered { start } else { None },
                    items,
                }
            }
            Tag::Table(alignments) => {
                let alignments = alignments.iter().map(align).collect();
                let mut header = Vec::new();
                let mut rows = Vec::new();
                while let Some((event, _)) = self.next() {
                    match event {
                        Event::Start(Tag::TableHead) => header = self.cells(TagEnd::TableHead),
                        Event::Start(Tag::TableRow) => rows.push(self.cells(TagEnd::TableRow)),
                        Event::End(TagEnd::Table) => break,
                        _ => {}
                    }
                }
                Block::Table {
                    alignments,
                    header,
                    rows,
                }
            }
            Tag::FootnoteDefinition(label) => Block::Footnote {
                label: label.to_string(),
                blocks: self.blocks(Some(TagEnd::FootnoteDefinition)),
            },
            other => {
                let end = other.to_end();
                Block::Paragraph(self.inlines(end))
            }
        })
    }

    fn cells(&mut self, until: TagEnd) -> Vec<Vec<Inline>> {
        let mut cells = Vec::new();
        while let Some((event, _)) = self.next() {
            match event {
                Event::Start(Tag::TableCell) => cells.push(self.inlines(TagEnd::TableCell)),
                Event::End(end) if *end == until => break,
                _ => {}
            }
        }
        cells
    }

    fn inlines(&mut self, until: TagEnd) -> Vec<Inline> {
        let mut inlines = Vec::new();
        self.inline_run(&mut inlines, InlineStyle::default(), &None, until);
        inlines
    }

    fn inline_run(
        &mut self,
        inlines: &mut Vec<Inline>,
        style: InlineStyle,
        link: &Option<String>,
        until: TagEnd,
    ) {
        while let Some(event) = self.peek() {
            if matches!(event, Event::End(end) if *end == until) {
                self.next();
                return;
            }
            self.inline_event(inlines, style, link);
        }
    }

    fn inline_event(
        &mut self,
        inlines: &mut Vec<Inline>,
        style: InlineStyle,
        link: &Option<String>,
    ) {
        let Some((event, _)) = self.next().cloned() else {
            return;
        };
        match event {
            Event::InlineHtml(html) | Event::Html(html) => {
                match crate::images::html_images(&html, style, link) {
                    Some(images) => inlines.extend(images),
                    None => push_inline(inlines, &html, style, link),
                }
            }
            Event::Text(text) => push_inline(inlines, &text, style, link),
            Event::Code(code) => push_inline(
                inlines,
                &code,
                InlineStyle {
                    code: true,
                    ..style
                },
                link,
            ),
            Event::InlineMath(math) | Event::DisplayMath(math) => push_inline(
                inlines,
                &math,
                InlineStyle {
                    math: true,
                    ..style
                },
                link,
            ),
            Event::SoftBreak => push_inline(inlines, " ", style, link),
            Event::HardBreak => push_inline(inlines, "\n", style, link),
            Event::FootnoteReference(label) => {
                push_inline(inlines, &format!("[{label}]"), style, link)
            }
            Event::TaskListMarker(checked) => {
                push_inline(inlines, if checked { "[x] " } else { "[ ] " }, style, link)
            }
            Event::Start(tag) => {
                if let Tag::Image {
                    dest_url, title, ..
                } = tag
                {
                    let mut alt = Vec::new();
                    self.inline_run(&mut alt, style, &None, TagEnd::Image);
                    inlines.push(Inline {
                        text: alt.into_iter().map(|inline| inline.text).collect(),
                        style,
                        link: link.clone(),
                        image: Some(InlineImage {
                            source: dest_url.to_string(),
                            title: (!title.is_empty()).then(|| title.to_string()),
                            ..InlineImage::default()
                        }),
                    });
                    return;
                }
                let end = tag.to_end();
                let (style, link) = match tag {
                    Tag::Emphasis => (
                        InlineStyle {
                            italic: true,
                            ..style
                        },
                        link.clone(),
                    ),
                    Tag::Strong => (
                        InlineStyle {
                            bold: true,
                            ..style
                        },
                        link.clone(),
                    ),
                    Tag::Strikethrough => (
                        InlineStyle {
                            strikethrough: true,
                            ..style
                        },
                        link.clone(),
                    ),
                    Tag::Link { dest_url, .. } => (style, Some(dest_url.to_string())),
                    _ => (style, link.clone()),
                };
                self.inline_run(inlines, style, &link, end);
            }
            Event::End(_) | Event::Rule => {}
        }
    }
}

fn is_inline_event(event: Option<&Event>) -> bool {
    match event {
        Some(Event::Start(tag)) => matches!(
            tag,
            Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. }
                | Tag::Superscript
                | Tag::Subscript
        ),
        Some(
            Event::Text(_)
            | Event::Code(_)
            | Event::InlineMath(_)
            | Event::InlineHtml(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::FootnoteReference(_)
            | Event::TaskListMarker(_),
        ) => true,
        _ => false,
    }
}
