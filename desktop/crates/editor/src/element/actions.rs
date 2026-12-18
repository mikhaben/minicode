use super::*;

impl Editor {
    pub(super) fn actions(
        &mut self,
        div: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div.on_action(cx.listener(|e, _: &Backspace, _, cx| e.backspace(cx)))
            .on_action(cx.listener(|e, _: &Delete, _, cx| e.edit(cx, |m| m.delete_forward(false))))
            .on_action(
                cx.listener(|e, _: &DeleteGroupLeft, _, cx| {
                    e.edit(cx, |m| m.delete_backward(true))
                }),
            )
            .on_action(
                cx.listener(|e, _: &DeleteGroupRight, _, cx| {
                    e.edit(cx, |m| m.delete_forward(true))
                }),
            )
            .on_action(cx.listener(|e, _: &DeleteToLineStart, _, cx| {
                e.edit(cx, |m| m.delete_to_line_start())
            }))
            .on_action(cx.listener(|e, _: &DeleteToLineEnd, _, cx| {
                e.edit(cx, |m| {
                    let selection = m.selection();
                    let range = if selection.is_empty() {
                        let line = m.doc().line_range(m.doc().line_of(selection.head));
                        let end = if selection.head == line.end {
                            m.doc().next_char_boundary(line.end)
                        } else {
                            line.end
                        };
                        selection.head..end
                    } else {
                        selection.range()
                    };
                    m.edit(
                        vec![(range.clone(), String::new())],
                        Selection::cursor(range.start),
                        EditKind::Delete,
                    );
                })
            }))
            .on_action(cx.listener(|e, _: &Left, _, cx| e.motion(Motion::CharLeft, false, cx)))
            .on_action(cx.listener(|e, _: &Right, _, cx| e.motion(Motion::CharRight, false, cx)))
            .on_action(cx.listener(|e, _: &SelectLeft, _, cx| e.motion(Motion::CharLeft, true, cx)))
            .on_action(
                cx.listener(|e, _: &SelectRight, _, cx| e.motion(Motion::CharRight, true, cx)),
            )
            .on_action(
                cx.listener(|e, _: &GroupLeft, _, cx| e.motion(Motion::GroupLeft, false, cx)),
            )
            .on_action(
                cx.listener(|e, _: &GroupRight, _, cx| e.motion(Motion::GroupRight, false, cx)),
            )
            .on_action(
                cx.listener(|e, _: &SelectGroupLeft, _, cx| e.motion(Motion::GroupLeft, true, cx)),
            )
            .on_action(
                cx.listener(|e, _: &SelectGroupRight, _, cx| {
                    e.motion(Motion::GroupRight, true, cx)
                }),
            )
            .on_action(
                cx.listener(|e, _: &LineStart, _, cx| e.motion(Motion::LineStart, false, cx)),
            )
            .on_action(cx.listener(|e, _: &LineEnd, _, cx| e.motion(Motion::LineEnd, false, cx)))
            .on_action(
                cx.listener(|e, _: &SelectLineStart, _, cx| e.motion(Motion::LineStart, true, cx)),
            )
            .on_action(
                cx.listener(|e, _: &SelectLineEnd, _, cx| e.motion(Motion::LineEnd, true, cx)),
            )
            .on_action(cx.listener(|e, _: &DocStart, _, cx| e.motion(Motion::DocStart, false, cx)))
            .on_action(cx.listener(|e, _: &DocEnd, _, cx| e.motion(Motion::DocEnd, false, cx)))
            .on_action(
                cx.listener(|e, _: &SelectDocStart, _, cx| e.motion(Motion::DocStart, true, cx)),
            )
            .on_action(cx.listener(|e, _: &SelectDocEnd, _, cx| e.motion(Motion::DocEnd, true, cx)))
            .on_action(cx.listener(|e, _: &Up, _, cx| e.vertical(false, false, cx)))
            .on_action(cx.listener(|e, _: &Down, _, cx| e.vertical(true, false, cx)))
            .on_action(cx.listener(|e, _: &SelectUp, _, cx| e.vertical(false, true, cx)))
            .on_action(cx.listener(|e, _: &SelectDown, _, cx| e.vertical(true, true, cx)))
            .on_action(cx.listener(|e, _: &PageUp, _, cx| e.page(false, false, cx)))
            .on_action(cx.listener(|e, _: &PageDown, _, cx| e.page(true, false, cx)))
            .on_action(cx.listener(|e, _: &SelectPageUp, _, cx| e.page(false, true, cx)))
            .on_action(cx.listener(|e, _: &SelectPageDown, _, cx| e.page(true, true, cx)))
            .on_action(cx.listener(|e, _: &SelectAll, _, cx| e.select(cx, |m| m.select_all())))
            .on_action(cx.listener(|e, _: &SelectLine, _, cx| e.select(cx, |m| m.select_line())))
            .on_action(cx.listener(|e, _: &SyntaxLeft, _, cx| e.syntax_motion(false, false, cx)))
            .on_action(cx.listener(|e, _: &SyntaxRight, _, cx| e.syntax_motion(true, false, cx)))
            .on_action(
                cx.listener(|e, _: &SelectSyntaxLeft, _, cx| e.syntax_motion(false, true, cx)),
            )
            .on_action(
                cx.listener(|e, _: &SelectSyntaxRight, _, cx| e.syntax_motion(true, true, cx)),
            )
            .on_action(cx.listener(|e, _: &SelectParentSyntax, _, cx| e.select_parent_syntax(cx)))
            .on_action(cx.listener(|e, _: &Copy, _, cx| {
                let clip = e.model.copy();
                e.copy_clip(clip, cx);
            }))
            .on_action(cx.listener(|e, _: &Cut, _, cx| {
                if !e.editable() {
                    return;
                }
                let clip = e.model.cut();
                e.after_change(false, cx);
                e.copy_clip(clip, cx);
            }))
            .on_action(cx.listener(|e, _: &Paste, _, cx| e.paste_text(cx)))
            .on_action(cx.listener(|e, _: &Undo, _, cx| {
                e.edit(cx, |m| {
                    m.undo();
                })
            }))
            .on_action(cx.listener(|e, _: &Redo, _, cx| {
                e.edit(cx, |m| {
                    m.redo();
                })
            }))
            .on_action(
                cx.listener(|e, _: &Newline, _, cx| e.with_typing(cx, typing::insert_newline)),
            )
            .on_action(
                cx.listener(|e, _: &InsertBlankLine, _, cx| e.edit(cx, |m| m.insert_blank_line())),
            )
            .on_action(cx.listener(|e, _: &Tab, window, cx| {
                if e.tab_focus {
                    window.focus_next(cx);
                    return;
                }
                e.with_typing(cx, |model, typing| {
                    typing::tab(model, typing);
                })
            }))
            .on_action(cx.listener(|e, _: &ShiftTab, window, cx| {
                if e.tab_focus {
                    window.focus_prev(cx);
                    return;
                }
                e.edit(cx, |m| m.indent_less())
            }))
            .on_action(cx.listener(|e, _: &IndentMore, _, cx| e.edit(cx, |m| m.indent_more())))
            .on_action(cx.listener(|e, _: &IndentLess, _, cx| e.edit(cx, |m| m.indent_less())))
            .on_action(cx.listener(|e, _: &Reindent, _, cx| {
                let Some(structure) = e.fresh_structure() else {
                    return;
                };
                e.edit(cx, |m| {
                    for line in m.selected_lines() {
                        typing::reindent_line(m, line, structure.queries());
                    }
                })
            }))
            .on_action(cx.listener(|e, _: &MoveLineUp, _, cx| {
                e.edit(cx, |m| {
                    m.move_lines(false);
                })
            }))
            .on_action(cx.listener(|e, _: &MoveLineDown, _, cx| {
                e.edit(cx, |m| {
                    m.move_lines(true);
                })
            }))
            .on_action(cx.listener(|e, _: &CopyLineUp, _, cx| e.edit(cx, |m| m.copy_lines(false))))
            .on_action(cx.listener(|e, _: &CopyLineDown, _, cx| e.edit(cx, |m| m.copy_lines(true))))
            .on_action(cx.listener(|e, _: &DeleteLine, _, cx| e.edit(cx, |m| m.delete_line())))
            .on_action(cx.listener(|e, _: &ToggleComment, _, cx| {
                e.edit(cx, |m| {
                    m.toggle_line_comment();
                })
            }))
            .on_action(cx.listener(|e, _: &ToggleBlockComment, _, cx| {
                e.edit(cx, |m| {
                    m.toggle_block_comment();
                })
            }))
            .on_action(cx.listener(|e, _: &MatchingBracket, _, cx| {
                let head = e.model.selection().head;
                if let Some(found) = bracket_match(e.model.doc(), &e.runs, head)
                    && let Some(end) = found.end
                {
                    let target = if end.start >= head {
                        end.end
                    } else {
                        end.start
                    };
                    e.select(cx, |m| m.set_selection(Selection::cursor(target)));
                }
            }))
            .on_action(cx.listener(|e, _: &Fold, _, cx| {
                let Some(structure) = e.fresh_structure() else {
                    return;
                };
                let doc = e.model.doc().clone();
                if e.folds
                    .fold_at(structure.queries().folds(), &doc, e.model.selection().head)
                {
                    e.collapse_selection_out_of_folds();
                    e.remeasure_all();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|e, _: &Unfold, _, cx| {
                let doc = e.model.doc().clone();
                if e.folds.unfold_at(&doc, e.model.selection().head) {
                    e.remeasure_all();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|e, _: &FoldAll, _, cx| {
                let Some(structure) = e.fresh_structure() else {
                    return;
                };
                e.folds.fold_all(structure.queries().folds());
                e.collapse_selection_out_of_folds();
                e.remeasure_all();
                cx.notify();
            }))
            .on_action(cx.listener(|e, _: &UnfoldAll, _, cx| {
                e.folds.unfold_all();
                e.remeasure_all();
                cx.notify();
            }))
            .on_action(cx.listener(|e, _: &Escape, window, cx| {
                if e.panel.is_some() {
                    e.close_search(window, cx);
                    return;
                }
                if e.selection_target().is_some() {
                    e.menu_dismissed = true;
                    cx.notify();
                    return;
                }
                e.select(cx, |m| m.simplify_selection());
            }))
            .on_action(cx.listener(|e, _: &Save, window, cx| {
                if let Some(handler) = e.on_save.clone() {
                    handler((), window, cx);
                }
            }))
            .on_action(cx.listener(|e, _: &ToggleTabFocus, _, cx| {
                e.tab_focus = !e.tab_focus;
                cx.notify();
            }))
    }
}
