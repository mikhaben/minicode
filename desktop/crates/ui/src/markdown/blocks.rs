use super::*;
use crate::type_scale::TypeScaled;

impl Context<'_> {
    fn text_colors(&self, content: &str) -> ColoredMarks {
        if let Some(find) = self.inline_find.borrow_mut().as_mut() {
            return find.take(content.len());
        }
        match self.marks {
            Some(marks) => match self.matcher {
                Some(matcher) => matcher(content)
                    .into_iter()
                    .map(|range| {
                        let color = match (&marks.current, self.current_in.get()) {
                            (Some((current, _)), Some(0)) => {
                                self.current_in.set(None);
                                *current
                            }
                            (_, Some(ahead)) => {
                                self.current_in.set(Some(ahead - 1));
                                marks.matched
                            }
                            _ => marks.matched,
                        };
                        (range, color)
                    })
                    .collect(),
                None => marks.colored(content),
            },
            None => Vec::new(),
        }
    }

    fn blocks(&self, id: &ElementId, blocks: &[Block]) -> AnyElement {
        let spacings: Vec<Spacing> = blocks
            .iter()
            .map(|block| self.look.spacing(block))
            .collect();
        let mut gaps = collapsed_gaps(&spacings);
        if matches!(blocks.first(), Some(Block::Heading { .. })) {
            gaps[0] = spacings[0].top;
        }
        div()
            .w_full()
            .min_w_0()
            .children(
                blocks
                    .iter()
                    .zip(gaps)
                    .enumerate()
                    .map(|(index, (block, gap))| {
                        let child =
                            ElementId::NamedChild(Arc::new(id.clone()), index.to_string().into());
                        div().w_full().mt(gap).child(self.block(child, block))
                    }),
            )
            .into_any_element()
    }

    pub(super) fn block(&self, id: ElementId, block: &Block) -> AnyElement {
        #[cfg(any(test, feature = "testing"))]
        gpui::frame_stats::count("markdown blocks built");
        let look = self.look;
        let piece = self.piece.take();
        let piece = piece.as_ref();
        match block {
            Block::Paragraph(inlines) => {
                self.text(id, inlines, look.text_size.px(), look.ink, None)
            }
            Block::Heading { level, inlines } => {
                let heading = look.headings[usize::from(level.clamp(&1, &6) - 1)];
                div()
                    .text_step(heading.size)
                    .line_height(heading.line_height)
                    .child(self.text(
                        id,
                        inlines,
                        heading.size.px(),
                        look.heading_ink,
                        Some(look.heading_weight),
                    ))
                    .into_any_element()
            }
            Block::Code {
                language,
                meta,
                code,
                closed,
            } => {
                let scroll = self.next_code_scroll();
                let diagram = crate::mermaid::diagram_of(
                    &look.code,
                    *closed,
                    language.as_deref(),
                    code,
                    (&self.drawing, self.window.scale_factor()),
                    &mut self.highlights.borrow_mut().1,
                );
                match diagram {
                    Some(diagram) => {
                        self.skip_focus_bytes(code.len());
                        crate::mermaid::diagram_frame(id, diagram)
                    }
                    None => match look.code.frame {
                        CodeFrame::Pill(copy) => {
                            self.code(id, language.as_deref(), code, copy, piece, scroll)
                        }
                        CodeFrame::Chrome(chrome) => self.chrome_code(
                            id,
                            &crate::mermaid::shown_fence(
                                &look.code,
                                CodeFence::parse(language.as_deref(), meta),
                            ),
                            code,
                            chrome,
                            piece,
                            scroll,
                        ),
                    },
                }
            }
            Block::Quote(blocks) => match (&look.alerts, split_alert(blocks)) {
                (Some(alerts), Some((alert, rest))) => {
                    let color = alerts.color(alert);
                    div()
                        .debug_selector(|| "markdown-alert".into())
                        .p(alerts.padding)
                        .rounded(alerts.radius)
                        .bg(mix(color, 0.14, alerts.surface))
                        .border_1()
                        .border_color(color.opacity(0.45))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(alerts.title_gap)
                                .mb(alerts.title_gap)
                                .text_color(color)
                                .font_weight(FontWeight(650.))
                                .child(Icon::new(alert_glyph(alert), alerts.icon_size, color))
                                .child(alert.title()),
                        )
                        .child(self.blocks(&id, &rest))
                        .into_any_element()
                }
                _ => div()
                    .border_l(look.quote.bar_width)
                    .border_color(look.quote.bar)
                    .pl(look.quote.padding_left)
                    .text_color(look.quote.ink)
                    .when(look.quote.italic, |quote| quote.italic())
                    .child(self.blocks(&id, blocks))
                    .into_any_element(),
            },
            Block::List { start, items } => self.list(id, *start, items, piece),
            Block::Table { header, rows, .. } => self.table(id, header, rows, piece),
            Block::Rule => div().h(px(1.)).w_full().bg(look.rule).into_any_element(),
            Block::Html(html) => div().child(html.trim_end().to_owned()).into_any_element(),
            Block::Math(math) => div()
                .font_family(look.mono_family.clone())
                .child(math.trim().to_owned())
                .into_any_element(),
            Block::Footnote { label, blocks } => div()
                .flex()
                .gap(px(6.))
                .child(format!("{label}."))
                .child(self.blocks(&id, blocks))
                .into_any_element(),
        }
    }

    pub(super) fn text(
        &self,
        id: ElementId,
        inlines: &[Inline],
        text_size: Pixels,
        ink: Hsla,
        weight: Option<FontWeight>,
    ) -> AnyElement {
        let linked = self.handlers.prose_links(inlines);
        let inlines = linked.as_ref();
        if inlines.iter().any(|inline| inline.image.is_some())
            && let Some(image) = &self.handlers.image
        {
            let contents = inlines
                .iter()
                .map(|inline| inline.image.as_ref().map(|_| image(inline, text_size)))
                .collect::<Vec<_>>();
            let content = shown_inline_text(inlines, |index| {
                matches!(contents[index], Some(ImageContent::Alt { .. }))
            });
            let previous = self
                .inline_find
                .replace(Some(InlineFind::new(self.text_colors(&content))));
            let mut children = Vec::new();
            let mut start = 0;
            for (at, (inline, content)) in inlines.iter().zip(contents).enumerate() {
                let Some(content) = content else { continue };
                if start < at {
                    children.push(self.text(
                        ElementId::NamedChild(Arc::new(id.clone()), format!("text-{start}").into()),
                        &inlines[start..at],
                        text_size,
                        ink,
                        weight,
                    ));
                }
                let image_id =
                    ElementId::NamedChild(Arc::new(id.clone()), format!("image-{at}").into());
                let element = match content {
                    ImageContent::Element(element) => {
                        self.skip_focus_bytes(inline.text.len());
                        div()
                            .id(image_id)
                            .max_w_full()
                            .child(element)
                            .into_any_element()
                    }
                    ImageContent::Alt { title } => {
                        if inline.text.trim().is_empty() {
                            self.skip_focus_bytes(inline.text.len());
                            children.push(div().id(image_id).into_any_element());
                            start = at + 1;
                            continue;
                        }
                        let mut alt = inline.clone();
                        alt.image = None;
                        alt.link = None;
                        alt.text = alt.text.trim().to_owned();
                        alt.style.italic = true;
                        let without_leading = inline.text.trim_start().len();
                        let shown = alt.text.len();
                        self.skip_focus_bytes(inline.text.len() - without_leading);
                        let text = self.text(
                            image_id.clone(),
                            &[alt],
                            text_size * 0.92,
                            self.look.quote.ink,
                            weight,
                        );
                        self.skip_focus_bytes(without_leading - shown);
                        div()
                            .id(image_id)
                            .debug_selector(|| "document-image-failed".into())
                            .when_some(title, |element, title| {
                                element.tooltip(crate::tooltip::tooltip(title))
                            })
                            .child(text)
                            .into_any_element()
                    }
                };
                children.push(match (&inline.link, &self.handlers.link) {
                    (Some(target), Some(handler)) => {
                        let (target, handler) = (target.clone(), handler.clone());
                        div()
                            .cursor_pointer()
                            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                                handler(&target, window, cx)
                            })
                            .child(element)
                            .into_any_element()
                    }
                    _ => element,
                });
                start = at + 1;
            }
            if start < inlines.len() {
                children.push(self.text(
                    ElementId::NamedChild(Arc::new(id.clone()), "text-end".into()),
                    &inlines[start..],
                    text_size,
                    ink,
                    weight,
                ));
            }
            self.inline_find.replace(previous);
            return div()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .when(
                    inlines.iter().any(|inline| {
                        inline
                            .image
                            .as_ref()
                            .and_then(|image| image.align.as_deref())
                            == Some("center")
                    }),
                    |row| row.justify_center(),
                )
                .when(
                    inlines.iter().any(|inline| {
                        inline
                            .image
                            .as_ref()
                            .and_then(|image| image.align.as_deref())
                            == Some("right")
                    }),
                    |row| row.justify_end(),
                )
                .children(children)
                .into_any_element();
        }
        let look = self.look;
        let base = self.window.text_style().font();
        let mut content = String::new();
        let mut runs = Vec::new();
        let mut links: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        let mut code_ranges: Vec<std::ops::Range<usize>> = Vec::new();
        let mut text_links = Vec::new();
        for inline in inlines {
            let start = content.len();
            content.push_str(&inline.text);
            let mut font = base.clone();
            if let Some(weight) = weight {
                font.weight = weight;
            }
            if inline.style.bold {
                font.weight = look.strong_weight;
            }
            if inline.style.italic {
                font.style = FontStyle::Italic;
            }
            if inline.style.code || inline.style.math {
                font.family = look.mono_family.clone();
            }
            let file = (inline.style.code && inline.link.is_none() && !inline.text.is_empty())
                .then(|| self.handlers.inline_file(&inline.text))
                .flatten();
            let is_link = inline.link.is_some() || file.is_some();
            let color = if is_link { look.link } else { ink };
            runs.push(TextRun {
                len: inline.text.len(),
                font,
                color,
                background_color: None,
                underline: (is_link && look.link_underline).then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: inline.style.strikethrough.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
            });
            if inline.style.code && !inline.text.is_empty() {
                if let Some(path) = file {
                    text_links.push(link_controls::TextLink {
                        range: start..content.len(),
                        label: inline.text.clone(),
                        target: link_controls::Target::File(path),
                        leading: px(0.),
                        forge: None,
                    });
                }
                match code_ranges.last_mut() {
                    Some(range) if range.end == start => range.end = content.len(),
                    _ => code_ranges.push(start..content.len()),
                }
            }
            if let Some(link) = &inline.link {
                match links.last_mut() {
                    Some((range, last)) if last == link && range.end == start => {
                        range.end = content.len()
                    }
                    _ => links.push((start..content.len(), link.clone())),
                }
            }
        }
        let chip = look.inline_code;
        let code_size = text_size * chip.em;
        let code_font = Font {
            family: look.mono_family.clone(),
            ..base.clone()
        };
        let sizes = code_ranges
            .iter()
            .map(|range| TextSize {
                range: range.clone(),
                size: code_size,
            })
            .collect();
        let forges: Vec<Option<SharedString>> = links
            .iter()
            .map(|(_, target)| {
                self.handlers
                    .references
                    .as_ref()
                    .and_then(|references| references.forge(target))
            })
            .collect();
        let lead = px(link_status::REFERENCE_ICON + link_status::REFERENCE_GAP);
        let mut gaps: Vec<TextGap> = code_ranges
            .iter()
            .flat_map(|range| {
                [(range.start, true), (range.end, false)].map(|(at, opens)| TextGap {
                    at,
                    width: chip.pad_x,
                    opens,
                })
            })
            .chain(
                links
                    .iter()
                    .zip(&forges)
                    .filter(|_| self.handlers.references.is_some())
                    .map(|((range, _), _)| TextGap {
                        at: range.start,
                        width: lead,
                        opens: true,
                    }),
            )
            .collect();
        gaps.sort_by_key(|gap| gap.at);
        let atomic = if chip.atomic {
            code_ranges.clone()
        } else {
            Vec::new()
        };
        let runs = mark_runs(runs, &self.text_colors(&content));
        let content = SharedString::from(content);
        let styled = StyledText::new(content.clone())
            .with_runs(runs)
            .with_gaps(gaps)
            .with_sizes(sizes)
            .with_atomic(atomic);
        let styled = self.focus_text(styled, content.len());
        let layout = styled.layout().clone();
        let link_layout = layout.clone();
        let controls_id = ElementId::NamedChild(Arc::new(id.clone()), "markdown-links".into());
        if self.handlers.link.is_some() {
            text_links.extend(
                links
                    .into_iter()
                    .zip(forges)
                    .map(|((range, target), forge)| link_controls::TextLink {
                        label: content[range.clone()]
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" "),
                        range,
                        target: link_controls::Target::Link(target),
                        leading: if self.handlers.references.is_some() {
                            lead
                        } else {
                            px(0.)
                        },
                        forge,
                    }),
            );
        }
        text_links.sort_by_key(|link| link.range.start);
        let text = wrap(
            self.fragments.as_ref(),
            content,
            layout.clone(),
            styled.into_any_element(),
        );
        let row = div()
            .min_w_0()
            .when(!code_ranges.is_empty(), |row| {
                let code_font = code_font.clone();
                row.relative().child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let code = GlyphMetrics::of(&code_font, code_size, window);
                            paint_inline_code(&layout, &code_ranges, &chip, code, window);
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .child(text);
        let row = VisiblePaint(row.into_any_element()).into_any_element();
        if !text_links.is_empty() {
            return link_controls::Controls {
                paint_web_marks: true,
                id: controls_id,
                child: row,
                layout: link_layout,
                links: text_links,
                chip,
                font: code_font,
                size: code_size,
                text_font: base,
                text_size,
                mark: look.ink,
                ring: look.link,
                always_underlined: look.link_underline,
                handlers: self.handlers.clone(),
            }
            .into_any_element();
        }
        row
    }

    fn selectable_code(
        &self,
        shown: String,
        runs: Vec<TextRun>,
        stream_bytes: usize,
    ) -> AnyElement {
        #[cfg(any(test, feature = "testing"))]
        {
            gpui::frame_stats::add("code bytes submitted", shown.len() as u32);
            gpui::frame_stats::add(
                "code bytes covered by runs",
                runs.iter().map(|run| run.len as u32).sum(),
            );
            gpui::frame_stats::add(
                "colored code runs submitted",
                runs.windows(2)
                    .filter(|pair| pair[0].color != pair[1].color)
                    .count() as u32,
            );
        }
        #[cfg(any(test, feature = "testing"))]
        let focus_start = gpui::frame_stats::observing_draws()
            .then(|| self.focus_start(shown.len()))
            .flatten();
        let shown = SharedString::from(shown);
        let styled = self.focus_text(StyledText::new(shown.clone()).with_runs(runs), stream_bytes);
        let layout = styled.layout().clone();
        let styled = styled.into_any_element();
        #[cfg(any(test, feature = "testing"))]
        let styled = if gpui::frame_stats::observing_draws() {
            paint_probe::code(styled, layout.clone(), focus_start)
        } else {
            styled
        };
        VisiblePaint(wrap(self.fragments.as_ref(), shown, layout, styled)).into_any_element()
    }

    fn code(
        &self,
        id: ElementId,
        language: Option<&str>,
        code: &str,
        copy: CopyLook,
        piece: Option<&pieces::Piece>,
        scroll: code_scroll::CodeScroll,
    ) -> AnyElement {
        let look = &self.look.code;
        let mut font = self.window.text_style().font();
        font.family = self.look.mono_family.clone();
        let (shown, runs) = self.code_text(language, code, piece, font, pieces::strip_newline);
        let whole = piece
            .and_then(|piece| piece.whole_code.as_deref())
            .map_or_else(
                || shown.clone(),
                |whole| pieces::strip_newline(whole).to_owned(),
            );
        let text = self.selectable_code(shown, runs, code.len());
        let copy = pieces::opens(piece).then(|| {
            div()
                .flex()
                .justify_end()
                .p(copy.row_padding)
                .child(CopyPill {
                    id: ElementId::NamedChild(Arc::new(id.clone()), "copy".into()),
                    code: whole,
                    language: language
                        .filter(|language| !language.is_empty())
                        .map(|language| SharedString::from(language.to_owned())),
                    look: copy,
                    handler: self.handlers.copy.clone(),
                })
        });
        div()
            .rounded(look.radius)
            .bg(look.fill)
            .border_1()
            .border_color(look.ring)
            .overflow_hidden()
            .when_some(piece, |frame, piece| piece.frame(frame))
            .children(copy)
            .child(
                self.code_scroller(
                    id,
                    scroll,
                    div()
                        .pl(look.padding_left)
                        .pr(look.padding_right)
                        .when(pieces::opens(piece), |body| body.pt(look.padding_top))
                        .when(pieces::closes(piece), |body| body.pb(look.padding_bottom))
                        .font_family(self.look.mono_family.clone())
                        .text_step(look.text_size)
                        .line_height(look.line_height)
                        .whitespace_nowrap()
                        .child(text),
                ),
            )
            .into_any_element()
    }

    fn chrome_code(
        &self,
        id: ElementId,
        fence: &CodeFence,
        code: &str,
        chrome: CodeChrome,
        piece: Option<&pieces::Piece>,
        scroll: code_scroll::CodeScroll,
    ) -> AnyElement {
        let look = &self.look.code;
        let mono = self.look.mono_family.clone();
        let mut font = self.window.text_style().font();
        font.family = mono.clone();
        let (shown, runs) = self.code_text(
            Some(fence.language.as_str()),
            code,
            piece,
            font.clone(),
            pieces::trim_newlines,
        );
        let (opens, closes) = (pieces::opens(piece), pieces::closes(piece));
        let child =
            |name: &str| ElementId::NamedChild(Arc::new(id.clone()), name.to_owned().into());
        let untagged = fence.file_path.is_none() && fence.language.is_empty();
        let plaintext = fence.is_plaintext();
        let label =
            (fence.file_path.is_none() && !plaintext).then(|| fence.language.to_lowercase());
        let header = (!untagged && opens).then(|| {
            div()
                .debug_selector(|| "markdown-code-header".into())
                .flex()
                .items_center()
                .min_h(chrome.header_height)
                .pl(chrome.header_padding_left)
                .py(chrome.header_padding_y)
                .text_color(chrome.ink)
                .children(label.map(|label| {
                    div()
                        .debug_selector(|| "markdown-code-label".into())
                        .font_family(mono.clone())
                        .text_step(chrome.label_size)
                        .font_weight(chrome.label_weight)
                        .line_height(chrome.label_line_height)
                        .child(label)
                }))
        });
        let overlay = || {
            div()
                .absolute()
                .top(chrome.overlay_top)
                .left(chrome.overlay_left)
                .flex()
                .line_height(chrome.overlay_line_height)
                .font_family(mono.clone())
                .text_step(chrome.label_size)
                .font_weight(chrome.label_weight)
                .text_color(chrome.ink)
                .whitespace_nowrap()
        };
        let path = fence.file_path.clone().filter(|_| opens).map(|path| {
            let target = CodePath {
                path: path.clone(),
                line: fence.start_line.filter(|line| *line > 0),
            };
            let text = div()
                .id(child("path"))
                .debug_selector(|| "markdown-code-path".into())
                .min_w_0()
                .truncate()
                .child(path);
            let text = match self.handlers.code_path.clone() {
                Some(handler) => text
                    .cursor_pointer()
                    .hover(move |text| text.text_color(chrome.link).underline())
                    .on_click(move |_, window, cx| handler(&target, window, cx)),
                None => text,
            };
            overlay().right(chrome.path_right).child(text)
        });
        let fallback =
            (opens && fence.file_path.is_none() && plaintext && !fence.language.is_empty()).then(
                || {
                    overlay().right(chrome.fallback_right).child(
                        div()
                            .debug_selector(|| "markdown-code-fallback".into())
                            .min_w_0()
                            .truncate()
                            .child(fence.language.to_lowercase()),
                    )
                },
            );
        let icon = fence.icon_file_name().filter(|_| opens).map(|name| {
            div()
                .debug_selector(|| "markdown-code-icon".into())
                .absolute()
                .top(chrome.overlay_top)
                .left(chrome.icon_left)
                .h(chrome.icon_size)
                .flex()
                .items_center()
                .child(file_type_icon(&name, chrome.icon_size))
        });
        let lines = shown.split('\n').count();
        #[cfg(any(test, feature = "testing"))]
        gpui::frame_stats::add("code lines submitted", lines as u32);
        let text_system = self.window.text_system();
        let font_id = text_system.resolve_font(&font);
        let drop = if fence.line_numbers {
            text_system.baseline_offset(font_id, look.text_size.px(), look.line_height)
                - text_system.baseline_offset(
                    font_id,
                    chrome.gutter.text_size.px(),
                    look.line_height,
                )
        } else {
            Pixels::ZERO
        };
        let row = look.line_height + drop;
        let (text_top, text_bottom) = match piece {
            None => (
                look.padding_top - drop / 2.,
                look.padding_bottom + drop / 2.,
            ),
            Some(_) => (
                if opens {
                    look.padding_top - drop / 2.
                } else {
                    Pixels::ZERO
                },
                if closes {
                    look.padding_bottom + drop / 2.
                } else {
                    Pixels::ZERO
                },
            ),
        };
        let gutter = fence.line_numbers.then(|| {
            let first = fence.first_line() + piece.map_or(0, |piece| piece.offset as u32);
            div()
                .debug_selector(|| "markdown-code-gutter".into())
                .flex_none()
                .w(chrome.gutter.width)
                .mr(chrome.gutter.gap)
                .map(|gutter| match piece {
                    None => gutter
                        .pt(look.padding_top + drop / 2.)
                        .pb(look.padding_bottom - drop / 2.),
                    Some(_) => gutter.relative().top(drop).pt(text_top).pb(text_bottom),
                })
                .text_right()
                .font_family(mono.clone())
                .text_step(chrome.gutter.text_size)
                .line_height(row)
                .text_color(chrome.gutter.ink)
                .child(line_numbers(first, lines))
        });
        let body = div()
            .debug_selector(|| "markdown-code-body".into())
            .flex()
            .pl(look.padding_left)
            .when(!untagged && opens, |body| {
                body.border_t_1().border_color(look.ring)
            })
            .children(gutter)
            .child(
                self.code_scroller(
                    id.clone(),
                    scroll,
                    div()
                        .pr(look.padding_right)
                        .pt(text_top)
                        .pb(text_bottom)
                        .font_family(mono.clone())
                        .text_step(look.text_size)
                        .line_height(row)
                        .whitespace_nowrap()
                        .child(self.selectable_code(shown, runs, code.len())),
                ),
            );
        div()
            .relative()
            .min_w_0()
            .child(
                div()
                    .rounded(look.radius)
                    .bg(look.fill)
                    .border_1()
                    .border_color(look.ring)
                    .overflow_hidden()
                    .when_some(piece, |frame, piece| piece.frame(frame))
                    .children(header)
                    .child(body),
            )
            .children(icon)
            .children(path)
            .children(fallback)
            .when(opens, |frame| {
                let whole = piece
                    .and_then(|piece| piece.whole_code.as_deref())
                    .unwrap_or(code);
                frame.child(CopyButton::new(
                    child("copy"),
                    whole.to_owned(),
                    chrome.copy,
                    self.handlers.copy.clone(),
                ))
            })
            .into_any_element()
    }

    fn list(
        &self,
        id: ElementId,
        start: Option<u64>,
        items: &[ListItem],
        piece: Option<&pieces::Piece>,
    ) -> AnyElement {
        let look = self.look;
        let offset = piece.map_or(0, |piece| piece.offset) as u64;
        div()
            .w_full()
            .children(items.iter().enumerate().map(|(index, item)| {
                let child = ElementId::NamedChild(Arc::new(id.clone()), index.to_string().into());
                let marker = match (item.checked, start) {
                    (Some(checked), _) => self.check(checked),
                    (None, Some(first)) => div()
                        .text_color(look.marker_ink)
                        .child(format!("{}.", first + offset + index as u64))
                        .into_any_element(),
                    (None, None) => div()
                        .text_color(look.marker_ink)
                        .child("•")
                        .into_any_element(),
                };
                div()
                    .w_full()
                    .relative()
                    .pl(look.list_indent)
                    .py(look.item_padding_y)
                    .min_h(look.line_height + look.item_padding_y * 2.)
                    .child(
                        div()
                            .absolute()
                            .top(look.item_padding_y)
                            .left_0()
                            .w(look.list_indent)
                            .flex()
                            .justify_end()
                            .pr(px(6.))
                            .child(marker),
                    )
                    .child(self.blocks(&child, &item.blocks))
            }))
            .into_any_element()
    }

    fn check(&self, checked: bool) -> AnyElement {
        let check = self.look.check;
        let size = self.look.text_size;
        div()
            .mt(size.px() * 0.25)
            .size(size.px())
            .rounded(size.px() * 0.25)
            .bg(if checked {
                check.checked_fill
            } else {
                check.fill
            })
            .when(!checked, |box_| box_.border_1().border_color(check.ring))
            .flex()
            .items_center()
            .justify_center()
            .text_color(check.check_ink)
            .text_step(size.em(0.85))
            .line_height(relative(1.))
            .when(checked, |box_| box_.child("✓"))
            .into_any_element()
    }
}
