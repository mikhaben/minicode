use gpui::Div;

use super::*;
use crate::type_scale::TypeScaled;

const READABLE_PROSE_EMS: f32 = 10.5;
const ROUNDING_SLACK: f32 = 1.;
const FITS_KEPT: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ColumnFit {
    narrowest: f32,
    natural: f32,
}

impl ColumnFit {
    fn widen(self, other: ColumnFit) -> ColumnFit {
        ColumnFit {
            narrowest: self.narrowest.max(other.narrowest),
            natural: self.natural.max(other.natural),
        }
    }

    fn padded(self, padding: f32) -> ColumnFit {
        ColumnFit {
            narrowest: (self.narrowest + padding).ceil() + ROUNDING_SLACK,
            natural: (self.natural + padding).ceil() + ROUNDING_SLACK,
        }
    }

    fn wrappable(self) -> f32 {
        (self.natural - self.narrowest).max(0.)
    }
}

fn fitted_column(cell: Div, fit: ColumnFit, last: bool) -> Div {
    let grow = fit.wrappable().sqrt();
    cell.flex_basis(px(fit.narrowest))
        .flex_shrink_0()
        .flex_grow(if last { grow.max(1.) } else { grow })
        .min_w(px(fit.narrowest))
        .when(!last, |cell| cell.max_w(px(fit.natural)))
}

enum TableOwner {
    Whole(std::sync::Weak<Block>),
    Top {
        top: std::sync::Weak<TopBlock>,
        header_ptr: usize,
        rows_ptr: usize,
    },
}

impl TableOwner {
    fn alive(&self) -> bool {
        match self {
            Self::Whole(block) => block.strong_count() > 0,
            Self::Top { top, .. } => top.strong_count() > 0,
        }
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Whole(a), Self::Whole(b)) => {
                a.strong_count() > 0 && std::sync::Weak::ptr_eq(a, b)
            }
            (
                Self::Top {
                    top: a,
                    header_ptr: ah,
                    rows_ptr: ar,
                },
                Self::Top {
                    top: b,
                    header_ptr: bh,
                    rows_ptr: br,
                },
            ) => a.strong_count() > 0 && std::sync::Weak::ptr_eq(a, b) && ah == bh && ar == br,
            _ => false,
        }
    }
}

struct KeptFits {
    table: TableOwner,
    key: FitKey,
    fits: Rc<Vec<ColumnFit>>,
}

#[derive(Clone, PartialEq)]
struct FitKey {
    family: SharedString,
    mono: SharedString,
    text: Pixels,
    header: Pixels,
    code_em: u32,
    code_pad_x: Pixels,
    code_atomic: bool,
    references: bool,
}

thread_local! {
    static KEPT: RefCell<Vec<KeptFits>> = const { RefCell::new(Vec::new()) };
}

impl Context<'_> {
    pub(super) fn table(
        &self,
        id: ElementId,
        header: &[Vec<Inline>],
        rows: &[Vec<Vec<Inline>>],
        piece: Option<&pieces::Piece>,
    ) -> AnyElement {
        let look = &self.look.table;
        let offset = piece.map_or(0, |piece| piece.offset);
        let whole = piece.and_then(|piece| piece.whole_table.clone());
        let scroll = self.next_table_scroll(whole.as_ref());
        let fits = match whole {
            Some(whole) => {
                let target = whole.clone();
                self.kept_fits(
                    TableOwner::Whole(Arc::downgrade(&whole)),
                    || match &*target {
                        Block::Table { header, rows, .. } => self.column_fits(header, rows),
                        _ => Vec::new(),
                    },
                )
            }
            None => match self.current_top.borrow().clone() {
                Some(top) => self.kept_fits(
                    TableOwner::Top {
                        top: Arc::downgrade(&top),
                        header_ptr: header.as_ptr() as usize,
                        rows_ptr: rows.as_ptr() as usize,
                    },
                    || self.column_fits(header, rows),
                ),
                None => Rc::new(self.column_fits(header, rows)),
            },
        };
        let min_width = fits.iter().map(|fit| fit.narrowest).sum::<f32>();
        let columns = fits.len();
        let cell = |row: usize, column: usize, inlines: &[Inline], head: bool| {
            let cell_id =
                ElementId::NamedChild(Arc::new(id.clone()), format!("{row}:{column}").into());
            let selector = format!("table-cell-{row}:{column}");
            fitted_column(div(), fits[column], column + 1 == columns)
                .debug_selector(move || selector.clone())
                .px(look.cell_padding_x)
                .py(look.cell_padding_y)
                .when(column > 0, |cell| cell.border_l_1().border_color(look.rule))
                .when(head, |cell| {
                    cell.text_step(look.header_size)
                        .when_some(look.header_fill, |cell, fill| cell.bg(fill))
                })
                .child(self.text(
                    cell_id,
                    inlines,
                    if head {
                        look.header_size.px()
                    } else {
                        look.text_size.px()
                    },
                    if head { look.header_ink } else { self.look.ink },
                    head.then_some(look.header_weight),
                ))
        };
        let row = |index: usize, cells: &[Vec<Inline>], head: bool| {
            div()
                .w_full()
                .flex()
                .when(index > 0, |row| row.border_t_1().border_color(look.rule))
                .children((0..columns).map(|column| {
                    cell(
                        index,
                        column,
                        cells.get(column).map_or(&[][..], Vec::as_slice),
                        head,
                    )
                }))
        };
        let scroll_id = ElementId::NamedChild(Arc::new(id.clone()), "scroll".into());
        let content = div()
            .w_full()
            .when(pieces::opens(piece), |table| {
                table.child(row(0, header, true))
            })
            .children(
                rows.iter()
                    .enumerate()
                    .map(|(index, cells)| row(offset + index + 1, cells, false)),
            );
        div()
            .rounded(look.radius)
            .border_1()
            .border_color(look.ring)
            .overflow_hidden()
            .when_some(look.fill, |table, fill| table.bg(fill))
            .when_some(piece, |table, piece| piece.frame(table))
            .text_step(look.text_size)
            .line_height(look.line_height)
            .child(self.table_scroller(
                scroll_id,
                scroll,
                min_width,
                pieces::closes(piece),
                content,
            ))
            .into_any_element()
    }

    fn kept_fits(
        &self,
        owner: TableOwner,
        compute: impl FnOnce() -> Vec<ColumnFit>,
    ) -> Rc<Vec<ColumnFit>> {
        let key = self.fit_key();
        let kept = KEPT.with_borrow(|kept| {
            kept.iter()
                .find(|kept| kept.table.same(&owner) && kept.key == key)
                .map(|kept| kept.fits.clone())
        });
        if let Some(fits) = kept {
            return fits;
        }
        let fits = Rc::new(compute());
        KEPT.with_borrow_mut(|kept| {
            kept.retain(|entry| entry.table.alive());
            if kept.len() >= FITS_KEPT {
                kept.remove(0);
            }
            kept.push(KeptFits {
                table: owner,
                key,
                fits: fits.clone(),
            });
        });
        fits
    }

    fn fit_key(&self) -> FitKey {
        FitKey {
            family: self.window.text_style().font().family,
            mono: self.look.mono_family.clone(),
            text: self.look.table.text_size.px(),
            header: self.look.table.header_size.px(),
            code_em: self.look.inline_code.em.to_bits(),
            code_pad_x: self.look.inline_code.pad_x,
            code_atomic: self.look.inline_code.atomic,
            references: self.handlers.references.is_some(),
        }
    }

    fn column_fits(&self, header: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>]) -> Vec<ColumnFit> {
        let look = &self.look.table;
        let columns = header
            .len()
            .max(rows.iter().map(Vec::len).max().unwrap_or(0));
        let readable = READABLE_PROSE_EMS * look.text_size.px().as_f32();
        let fits = (0..columns)
            .map(|column| {
                let header_fit = header.get(column).map_or_else(ColumnFit::default, |cell| {
                    self.cell_fit(cell, look.header_size.px(), Some(look.header_weight))
                });
                let mut fit = rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .map(|cell| self.cell_fit(cell, look.text_size.px(), None))
                    .fold(header_fit, ColumnFit::widen);
                fit.narrowest = fit.narrowest.max(fit.natural.min(readable));
                let border = if column > 0 { 1. } else { 0. };
                fit.padded(2. * look.cell_padding_x.as_f32() + border)
            })
            .collect();
        #[cfg(any(test, feature = "testing"))]
        gpui::frame_stats::count("markdown table fits computed");
        fits
    }

    fn cell_fit(&self, inlines: &[Inline], size: Pixels, weight: Option<FontWeight>) -> ColumnFit {
        let look = self.look;
        let chip = look.inline_code;
        let chip_pads = 2. * chip.pad_x.as_f32();
        let reference = link_status::REFERENCE_ICON + link_status::REFERENCE_GAP;
        let base = self.window.text_style().font();
        let system = self.window.text_system();
        let measure = |text: &str, font: &Font, size: Pixels| {
            if text.is_empty() {
                return 0.;
            }
            let text = text.replace('\n', " ");
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            system
                .shape_line(SharedString::from(text), size, &[run], None)
                .width
                .as_f32()
        };
        let space_slack = measure(" ", &base, size);
        let mut fit = ColumnFit::default();
        let mut cluster = 0_f32;
        let mut code_before = false;
        let mut link_before: Option<&str> = None;
        for inline in inlines {
            if inline.text.is_empty() {
                continue;
            }
            let code = inline.style.code;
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
            let inline_size = if code { size * chip.em } else { size };
            let link = inline.link.as_deref();
            let lead =
                if self.handlers.references.is_some() && link.is_some() && link != link_before {
                    reference
                } else {
                    0.
                };
            fit.natural += measure(&inline.text, &font, inline_size) + lead;
            if code && !code_before {
                fit.natural += chip_pads;
            }
            if code && chip.atomic {
                let extra_pads = if code_before { 0. } else { chip_pads };
                cluster += lead + measure(&inline.text, &font, inline_size) + extra_pads;
                fit.narrowest = fit.narrowest.max(cluster + space_slack);
            } else {
                let pad = if code && !code_before { chip_pads } else { 0. };
                let starts_ws = inline.text.chars().next().is_some_and(char::is_whitespace);
                let ends_ws = inline
                    .text
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace);
                if starts_ws {
                    cluster = 0.;
                }
                let parts: Vec<&str> = inline.text.split_whitespace().collect();
                for (index, word) in parts.iter().enumerate() {
                    let width = measure(word, &font, inline_size)
                        + if index == 0 { lead + pad } else { 0. };
                    if index == 0 && !starts_ws {
                        cluster += width;
                    } else {
                        cluster = width;
                    }
                    fit.narrowest = fit.narrowest.max(cluster + space_slack);
                }
                if parts.is_empty() || ends_ws {
                    cluster = 0.;
                }
            }
            code_before = code;
            link_before = link;
        }
        fit.narrowest = fit.narrowest.min(fit.natural);
        fit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_owner_weak_references_release_dropped_blocks() {
        let block = Arc::new(Block::Paragraph(Vec::new()));
        let owner = TableOwner::Whole(Arc::downgrade(&block));
        assert!(owner.alive());
        assert!(owner.same(&TableOwner::Whole(Arc::downgrade(&block))));
        drop(block);
        assert!(!owner.alive());
        let replacement = Arc::new(Block::Paragraph(Vec::new()));
        assert!(!owner.same(&TableOwner::Whole(Arc::downgrade(&replacement))));
    }
}
