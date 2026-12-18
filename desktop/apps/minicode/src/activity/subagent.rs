use std::hash::{DefaultHasher, Hash, Hasher};

use minicode_ui::document::{DocumentRow, document_rows, row_gap, row_signatures};
use minicode_ui::list::Row;

use super::*;

struct SubagentShape<'b> {
    tool: &'b ToolBlock,
    steps: &'b [AgentStep],
    report: Option<&'b str>,
    failed: bool,
    active: bool,
    open: bool,
    openable: bool,
    state: CallState,
    native_status: Option<NativeAgentStatus>,
    label: String,
    name: String,
    key: String,
    id: String,
    counted: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubagentKey {
    Head,
    Phase(String),
    Report(u64, usize),
    PlainReport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Head,
    Phase(usize),
    Report(usize),
    PlainReport,
}

pub struct SubagentRows {
    pub rows: Vec<Row<SubagentKey>>,
    parts: Vec<Part>,
    phases: Vec<ActivityPhase>,
    report: Vec<DocumentRow>,
    done: bool,
}

fn hashed(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl Activity<'_> {
    pub(crate) fn subagent_line(
        &self,
        block: &Block,
        tool: &ToolBlock,
        native: Option<&NativeAgent>,
        live: bool,
    ) -> AnyElement {
        let theme = self.theme;
        let shape = self.subagent_shape(block, tool, native, live);
        let line = self.subagent_head(&shape, native);
        let trail = shape.open.then(|| {
            let step_blocks = shape.steps.iter().map(step_block).collect::<Vec<_>>();
            let report = shape.report.map(|report| {
                let body = match self.report_document(&shape) {
                    Some(document) => self
                        .linked(
                            SharedString::from(report_key(&tool.id)),
                            document.blocks().to_vec(),
                            self.look.clone(),
                        )
                        .into_any_element(),
                    None => self.plain_report(&shape, report),
                };
                rail_step(
                    div().py(px(ROW_PAD_Y)).child(body).into_any_element(),
                    true,
                    theme,
                )
            });
            let selector = format!("{}-trail", shape.id);
            div()
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .min_w_0()
                .w_full()
                .pb(px(ROW_PAD_Y))
                .child(self.phases_in(&step_blocks, !shape.active))
                .children(report)
        });
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .child(line)
            .children(trail)
            .into_any_element()
    }

    pub(crate) fn subagent_rows(
        &self,
        block: &Block,
        tool: &ToolBlock,
        native: Option<&NativeAgent>,
        live: bool,
    ) -> SubagentRows {
        let shape = self.subagent_shape(block, tool, native, live);
        let head = hashed((
            shape.open,
            shape.active,
            shape.failed,
            &shape.counted,
            &shape.name,
            shape
                .native_status
                .as_ref()
                .map(|status| (status.kind == NativeStatusKind::Running, status.failed)),
        ));
        let mut rows = vec![Row {
            key: SubagentKey::Head,
            signature: head,
        }];
        let mut parts = vec![Part::Head];
        let (mut phases, mut report) = (Vec::new(), Vec::new());
        let done = !shape.active;
        if shape.open {
            let step_blocks = shape.steps.iter().map(step_block).collect::<Vec<_>>();
            phases = build_activity_phases(&step_blocks);
            let last = phases.len().saturating_sub(1);
            for (index, phase) in phases.iter().enumerate() {
                let active = !done && index == last;
                let open = self.open.get(&phase.id).copied();
                rows.push(Row {
                    key: SubagentKey::Phase(phase.id.clone()),
                    signature: hashed((phase.steps.len(), active, open, shape.report.is_some())),
                });
                parts.push(Part::Phase(index));
            }
            match (shape.report, self.report_document(&shape)) {
                (Some(_), Some(document)) => {
                    report = document_rows(document.blocks());
                    let signatures = row_signatures(document.text(), &report, true);
                    for (index, (row, signature)) in report.iter().zip(signatures).enumerate() {
                        rows.push(Row {
                            key: SubagentKey::Report(row.block.id.0, row.part),
                            signature,
                        });
                        parts.push(Part::Report(index));
                    }
                }
                (Some(text), None) => {
                    rows.push(Row {
                        key: SubagentKey::PlainReport,
                        signature: hashed((text, shape.failed)),
                    });
                    parts.push(Part::PlainReport);
                }
                (None, _) => {}
            }
        }
        SubagentRows {
            rows,
            parts,
            phases,
            report,
            done,
        }
    }

    pub(crate) fn subagent_row(
        &self,
        block: &Block,
        tool: &ToolBlock,
        native: Option<&NativeAgent>,
        live: bool,
        rows: &SubagentRows,
        index: usize,
    ) -> AnyElement {
        let theme = self.theme;
        let shape = self.subagent_shape(block, tool, native, live);
        let ends = index + 1 == rows.parts.len() && index > 0;
        let shown = match rows.parts[index] {
            Part::Head => return self.subagent_head(&shape, native),
            Part::Phase(at) => {
                let active = !rows.done && at + 1 == rows.phases.len();
                div()
                    .when(at > 0, |row| row.pt(px(PHASES_GAP)))
                    .child(self.phase(&rows.phases[at], active))
                    .into_any_element()
            }
            Part::Report(at) => {
                let markdown = self
                    .linked(
                        rows.report[at].id(&format!("{}-", report_key(&tool.id))),
                        vec![rows.report[at].block.clone()],
                        self.look.clone(),
                    )
                    .piece(rows.report[at].piece.clone());
                let body = div()
                    .pt(match at {
                        0 => px(ROW_PAD_Y),
                        _ => row_gap(&rows.report, at, self.look),
                    })
                    .when(ends, |body| body.pb(px(ROW_PAD_Y)))
                    .child(markdown)
                    .into_any_element();
                match at {
                    0 => rail_step(body, true, theme).into_any_element(),
                    _ => div().pl(px(STEP_PAD_LEFT)).child(body).into_any_element(),
                }
            }
            Part::PlainReport => {
                let body = self.plain_report(&shape, shape.report.unwrap_or_default());
                rail_step(
                    div().py(px(ROW_PAD_Y)).child(body).into_any_element(),
                    true,
                    theme,
                )
                .into_any_element()
            }
        };
        div()
            .min_w_0()
            .w_full()
            .when(ends, |row| row.pb(px(ROW_PAD_Y)))
            .child(shown)
            .into_any_element()
    }

    fn report_document(&self, shape: &SubagentShape) -> Option<&Document> {
        match shape.failed {
            false => self.documents.get(&report_key(&shape.tool.id)),
            true => None,
        }
    }

    fn plain_report(&self, shape: &SubagentShape, report: &str) -> AnyElement {
        div()
            .font_family(self.look.mono_family.clone())
            .text_step(REPORT_TEXT)
            .line_height(px(LINE))
            .text_color(if shape.failed {
                self.theme.failed.opacity(REPORT_FAILED_ALPHA)
            } else {
                self.theme.text_secondary
            })
            .child(report.to_owned())
            .into_any_element()
    }

    fn subagent_shape<'b>(
        &self,
        block: &'b Block,
        tool: &'b ToolBlock,
        native: Option<&NativeAgent>,
        live: bool,
    ) -> SubagentShape<'b> {
        let block_state = tool_call_state(block);
        let failed = block_state == CallState::Rejected;
        let native_status = native.map(native_agent_status);
        let state = match native.and_then(|native| native.execution.as_ref()) {
            Some(execution) if execution.state == NativeExecutionState::Failed => {
                CallState::Rejected
            }
            Some(execution) if execution.state.live() => CallState::Pending,
            _ if native.is_some() => CallState::Accepted,
            _ => block_state,
        };
        let active = match &native_status {
            Some(status) => status.kind == NativeStatusKind::Running,
            None => live && state == CallState::Pending,
        };
        let steps = tool
            .agent_run
            .as_ref()
            .map_or(&[][..], |run| run.steps.as_slice());
        let report = subagent_report(block);
        let label = subagent_label(tool);
        let name = native.map_or_else(|| subagent_name(&label), |native| native.name.clone());
        let key = subagent_key(tool, native);
        let id = subagent_line_id(&key);
        let counted = subagent_steps_line(state, steps);
        let openable = !steps.is_empty() || report.is_some();
        let open = self.actions.open_subagent.is_none()
            && openable
            && self.subagents_open.get(&key).copied().unwrap_or(failed);
        SubagentShape {
            tool,
            steps,
            report,
            failed,
            active,
            open,
            openable,
            state,
            native_status,
            label,
            name,
            key,
            id,
            counted,
        }
    }

    fn subagent_head(&self, shape: &SubagentShape, native: Option<&NativeAgent>) -> AnyElement {
        let theme = self.theme;
        let SubagentShape {
            tool,
            steps,
            failed,
            active,
            open,
            openable,
            state,
            ref label,
            ref name,
            ref key,
            ref id,
            ref counted,
            ..
        } = *shape;
        let (name, key, id) = (name.clone(), key.clone(), id.clone());
        let orb_state = match shape.native_status.as_ref() {
            Some(status) if super::asks_a_question(status) => OrbState::Question,
            Some(status) if status.kind == NativeStatusKind::Waiting => OrbState::Attention,
            Some(status) if status.failed => OrbState::Error,
            _ if state == CallState::Rejected => OrbState::Error,
            _ if active => OrbState::Working,
            Some(status)
                if matches!(
                    status.kind,
                    NativeStatusKind::Unknown | NativeStatusKind::Unavailable
                ) =>
            {
                OrbState::Idle
            }
            _ if state == CallState::Pending => OrbState::Idle,
            _ => OrbState::Done,
        };
        let status = if let (Some(native), Some(status)) = (native, shape.native_status.clone()) {
            Some(self.native_status(&id, native, status, steps))
        } else if active {
            Some(
                shimmer(
                    format!("{id}-working"),
                    if counted.is_empty() {
                        WORKING.to_owned()
                    } else {
                        format!("Working \u{b7} {counted}")
                    },
                    theme,
                )
                .into_any_element(),
            )
        } else if failed {
            Some(
                div()
                    .text_color(theme.failed)
                    .child(FAILED)
                    .into_any_element(),
            )
        } else if state == CallState::Pending {
            None
        } else {
            Some(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .child(Icon::new(HugeIcon::Check, px(ICON), theme.done))
                    .child(div().min_w_0().truncate().child(if counted.is_empty() {
                        DONE.to_owned()
                    } else {
                        format!("{DONE} \u{b7} {counted}")
                    }))
                    .into_any_element(),
            )
        };
        let orb = AgentOrb {
            id: format!("{id}-orb"),
            agent: native.map_or_else(|| tool.id.clone(), |native| native.id.clone()),
            state: orb_state,
        }
        .into_any_element();
        let opens = self.actions.open_subagent.clone();
        let title = name.clone();
        let pill = signature_pill(&id, orb, Some(name), openable || opens.is_some(), theme);
        let selector = id.clone();
        let mut line = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || selector.clone())
            .tooltip(tooltip(subagent_brief(label)))
            .group(id.clone())
            .flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap(px(LINE_GAP))
            .py(px(ROW_PAD_Y))
            .rounded_full()
            .child(pill)
            .children(status.map(|status| {
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .text_step(TEXT)
                    .text_color(theme.text_tertiary)
                    .child(status)
            }));
        if opens.is_some() || openable {
            line = line
                .named(gpui::Role::Button, title.clone())
                .cursor_pointer()
                .reachable(minicode_outline(theme));
        }
        if opens.is_none() && openable {
            line = line.aria_expanded(open);
        }
        if let Some(opens) = opens {
            let block_id = tool.id.clone();
            let agent_id = native.map(|native| native.id.clone());
            line = line.on_click(move |_, window, cx| {
                cx.stop_propagation();
                opens(&block_id, agent_id.as_deref(), &title, window, cx);
            });
        } else if openable {
            let toggle = self.actions.toggle_subagent.clone();
            line = line.on_click(move |_, window, cx| {
                cx.stop_propagation();
                toggle(&key, !open, window, cx);
            });
        }
        line.into_any_element()
    }
}
