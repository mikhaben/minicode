use std::ops::Range;

use gpui::Role;
use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px, relative,
};
use minicode_app_client::rules::mcp::{
    McpAvailability, McpPickerRow, McpTag, claude_mcp_health, mcp_context_text, mcp_picker_servers,
    mcp_tag_parts, new_mcp_tag, same_mcp_server, tagged_mcp_servers,
};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::context::{
    McpConnection, McpCwdParams, McpServers, McpTopic,
};
use minicode_theme::{RADIUS_DESKTOP, SHADOW_PANEL};
use minicode_ui::a11y::Named;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::harness::harness_mark;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;

use super::view::surface;
use super::{ComposerMenus, MenusEvent};
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TextStep, TypeScaled};

pub const MCP_PICKER: &str = "mcp-server-picker";
pub const MCP_PLACEHOLDER: &str = "Search MCP servers…";
pub const MANAGE_MCP: &str = "Manage MCP Servers…";
const MCP_LABEL: &str = "Search MCP servers";
const MCP_LIST: &str = "MCP servers";
const BACK: &str = "Back to the conversation (Esc)";
const CHECKING: &str = "Checking MCP servers…";
const NO_MATCH: &str = "No matching MCP servers";
const NONE_FOUND: &str = "No MCP servers found";
const AVAILABLE: &str = "Available";
const LIST_MAX: f32 = 184.;
const LIST_VIEWPORT: f32 = 0.45;
const ROW_HEIGHT: f32 = 44.;
const NAME_TEXT: TextStep = PX_13;
const DETAIL_TEXT: TextStep = PX_11;
const NOTE_TEXT: TextStep = PX_12;
const ICON: f32 = 14.;
const MARK: f32 = 16.;
const BACK_ICON: f32 = 16.;
const BACK_SIDE: f32 = 28.;

pub(super) struct McpPicker {
    query: Entity<Field>,
    active: usize,
    insert_at: usize,
    listing: Option<McpServers>,
    error: Option<String>,
    _changes: Subscription,
    _feed: Option<Task<()>>,
}

fn provider_label(provider: &str) -> &str {
    match provider {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "opencode" => "OpenCode",
        other => other,
    }
}

fn byte_at(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (byte, ch) in text.char_indices() {
        if seen >= units {
            return byte;
        }
        seen += ch.len_utf16();
    }
    text.len()
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

pub(super) fn without_token(text: &str, token: &Range<usize>) -> String {
    let start = byte_at(text, token.start);
    let end = byte_at(text, token.end);
    let rest = &text[end..];
    let rest = rest
        .strip_prefix(|c: char| c.is_whitespace())
        .unwrap_or(rest);
    format!("{}{rest}", &text[..start])
}

fn first_selectable(rows: &[McpPickerRow]) -> usize {
    rows.iter()
        .position(|row| row.availability == McpAvailability::Available)
        .unwrap_or(0)
}

impl ComposerMenus {
    pub fn mcp_open(&self) -> bool {
        self.mcp_picker.is_some()
    }

    pub fn with_mcp_context(&self, text: &str) -> String {
        mcp_context_text(&tagged_mcp_servers(text, &self.mcp_tags), text)
    }

    pub fn mcp_highlights(&self, text: &str) -> Vec<Range<usize>> {
        mcp_tag_parts(text, &self.mcp_tags)
            .into_iter()
            .filter(|part| part.tag.is_some())
            .map(|part| units(&text[..part.range.start])..units(&text[..part.range.end]))
            .collect()
    }

    pub fn mcp_tags(&self) -> &[McpTag] {
        &self.mcp_tags
    }

    pub fn restore_mcp_tags(&mut self, tags: Vec<McpTag>) {
        self.mcp_tags = tags;
    }

    pub(super) fn drop_absent_mcp_tags(&mut self) {
        let text = &self.text;
        self.mcp_tags
            .retain(|tag| !tagged_mcp_servers(text, std::slice::from_ref(tag)).is_empty());
    }

    pub(super) fn open_mcp(&mut self, insert_at: usize, cx: &mut Context<Self>) {
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder(MCP_PLACEHOLDER, cx);
            field.set_label(MCP_LABEL);
            field
        });
        let changes = cx.subscribe(&query, |menus: &mut Self, _, event, cx| {
            if matches!(event, FieldEvent::Changed) {
                menus.reset_mcp_active(cx);
            }
        });
        let cwd = self
            .context
            .as_ref()
            .map(|context| context.execution_cwd.clone())
            .unwrap_or_default();
        let feed = match self.machine.subscribe::<McpTopic>(McpCwdParams { cwd }, cx) {
            Ok(mut feed) => Some(cx.spawn(async move |menus, cx| {
                while let Some(step) = feed.next().await {
                    let gone = menus.update(cx, |menus, cx| {
                        if let Some(picker) = &mut menus.mcp_picker {
                            match step {
                                Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                    picker.listing = Some(data);
                                    picker.error = None;
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    picker.error =
                                        Some(format!("MCP servers unavailable ({error})"));
                                }
                            }
                        }
                        menus.reset_mcp_active(cx);
                    });
                    if gone.is_err() {
                        return;
                    }
                }
            })),
            Err(error) => {
                self.focus_request = Some(query.focus_handle(cx));
                self.mcp_picker = Some(McpPicker {
                    query,
                    active: 0,
                    insert_at,
                    listing: None,
                    error: Some(format!("MCP servers unavailable ({error})")),
                    _changes: changes,
                    _feed: None,
                });
                cx.notify();
                return;
            }
        };
        self.focus_request = Some(query.focus_handle(cx));
        self.mcp_picker = Some(McpPicker {
            query,
            active: 0,
            insert_at,
            listing: None,
            error: None,
            _changes: changes,
            _feed: feed,
        });
        cx.notify();
    }

    pub(super) fn close_mcp(&mut self, refocus: bool, cx: &mut Context<Self>) {
        if self.mcp_picker.take().is_some() {
            if refocus {
                self.focus_request = Some(self.return_focus.clone());
            }
            cx.notify();
        }
    }

    fn harness(&self) -> &str {
        self.context
            .as_ref()
            .map_or("", |context| context.harness.as_str())
    }

    pub fn mcp_rows(&self, cx: &gpui::App) -> Vec<McpPickerRow> {
        let Some(picker) = &self.mcp_picker else {
            return Vec::new();
        };
        let Some(listing) = picker.listing.as_ref().filter(|_| picker.error.is_none()) else {
            return Vec::new();
        };
        let connections: Vec<McpConnection> = listing
            .servers
            .iter()
            .map(|server| server.connection.clone())
            .collect();
        mcp_picker_servers(
            &connections,
            self.harness(),
            &claude_mcp_health(&listing.servers),
            picker.query.read(cx).text(),
        )
    }

    fn reset_mcp_active(&mut self, cx: &mut Context<Self>) {
        let first = first_selectable(&self.mcp_rows(cx));
        if let Some(picker) = &mut self.mcp_picker {
            picker.active = first;
        }
        cx.notify();
    }

    pub(super) fn step_mcp(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rows = self.mcp_rows(cx);
        let selectable: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.availability == McpAvailability::Available)
            .map(|(index, _)| index)
            .collect();
        let Some(picker) = &mut self.mcp_picker else {
            return;
        };
        if selectable.is_empty() {
            return;
        }
        let count = selectable.len();
        let at = selectable.iter().position(|index| *index == picker.active);
        let next = match (at, forward) {
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        picker.active = selectable[next];
        cx.notify();
    }

    pub(super) fn pick_active_mcp(&mut self, cx: &mut Context<Self>) {
        let active = self.mcp_picker.as_ref().map_or(0, |picker| picker.active);
        if let Some(row) = self.mcp_rows(cx).into_iter().nth(active)
            && row.availability == McpAvailability::Available
        {
            self.pick_mcp(&row.server, cx);
        }
    }

    fn pick_mcp(&mut self, server: &McpConnection, cx: &mut Context<Self>) {
        let insert_at = self
            .mcp_picker
            .as_ref()
            .map_or(0, |picker| picker.insert_at);
        let previous = self
            .mcp_tags
            .iter()
            .find(|tag| same_mcp_server(&tag.server, server))
            .cloned();
        let tag = previous
            .clone()
            .unwrap_or_else(|| new_mcp_tag(server, &self.mcp_tags));
        if previous.is_none() {
            self.mcp_tags.push(tag.clone());
        }
        let present = !tagged_mcp_servers(&self.text, std::slice::from_ref(&tag)).is_empty();
        self.close_mcp(true, cx);
        if previous.is_some() && present {
            return;
        }
        let at = byte_at(&self.text, insert_at.min(units(&self.text)));
        let (before, after) = self.text.split_at(at);
        let leading = if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            " "
        } else {
            ""
        };
        let trailing = if after.starts_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        let insertion = format!("{leading}{}{trailing}", tag.token);
        let caret = units(before) + units(&insertion);
        let text = format!("{before}{insertion}{after}");
        cx.emit(MenusEvent::Insert { text, caret });
    }

    fn manage_mcp(&mut self, cx: &mut Context<Self>) {
        self.close_mcp(false, cx);
        cx.emit(MenusEvent::ManageMcp);
    }

    fn mcp_row(
        &self,
        index: usize,
        row: McpPickerRow,
        active: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = *theme(cx);
        let available = row.availability == McpAvailability::Available;
        let highlighted = available && index == active;
        let detail = if available {
            AVAILABLE.to_owned()
        } else {
            row.detail.to_owned()
        };
        let detail_color = if row.availability == McpAvailability::Authentication {
            look.needs
        } else {
            look.text_tertiary
        };
        let server = row.server.clone();
        let label = row.server.name.clone();
        div()
            .id(("mcp-row", index))
            .debug_selector(move || format!("mcp-row-{index}"))
            .named(Role::ListBoxOption, label)
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(ROW_HEIGHT))
            .w_full()
            .px(px(8.))
            .py(px(6.))
            .rounded(RADIUS_DESKTOP.sm)
            .when(available, |row| {
                row.cursor_pointer()
                    .text_color(look.text)
                    .when(highlighted, |row| row.bg(look.fill_selected))
                    .when(!highlighted, |row| {
                        row.hover(move |style| style.bg(look.fill_subtle))
                    })
                    .on_hover(cx.listener(move |menus, hovered: &bool, _, cx| {
                        if let Some(picker) = &mut menus.mcp_picker
                            && *hovered
                            && picker.active != index
                        {
                            picker.active = index;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |menus, _, window, cx| {
                        menus.pick_mcp(&server, cx);
                        if let Some(focus) = menus.take_focus() {
                            window.focus(&focus, cx);
                        }
                    }))
            })
            .when(!available, |row| row.text_color(look.text_faint))
            .child(harness_mark(&row.server.provider, px(MARK), look.text))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .truncate()
                            .text_step(NAME_TEXT)
                            .child(row.server.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_step(DETAIL_TEXT)
                            .text_color(look.text_tertiary)
                            .child(format!(
                                "{} · {}",
                                provider_label(row.server.provider.as_str()),
                                row.server.scope
                            )),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.4))
                    .truncate()
                    .text_step(DETAIL_TEXT)
                    .text_color(detail_color)
                    .child(detail),
            )
            .into_any_element()
    }

    pub(super) fn render_mcp(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = &self.mcp_picker else {
            return div().into_any_element();
        };
        let look = *theme(cx);
        let query = picker.query.clone();
        let active = picker.active;
        let searching = !picker.query.read(cx).text().is_empty();
        let note = |text: String, color| {
            div()
                .px(px(8.))
                .py(px(8.))
                .text_step(NOTE_TEXT)
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let body = if let Some(error) = &picker.error {
            note(error.clone(), look.failed)
        } else if picker.listing.is_none() {
            note(CHECKING.to_owned(), look.text_tertiary)
        } else {
            let rows = self.mcp_rows(cx);
            if rows.is_empty() {
                note(
                    if searching { NO_MATCH } else { NONE_FOUND }.to_owned(),
                    look.text_tertiary,
                )
            } else {
                div()
                    .children(
                        rows.into_iter()
                            .enumerate()
                            .map(|(index, row)| self.mcp_row(index, row, active, cx)),
                    )
                    .into_any_element()
            }
        };
        let header = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(look.stroke_control)
            .px(px(12.))
            .py(px(8.))
            .child(Icon::new(HugeIcon::Search, px(ICON), look.text_tertiary))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_step(NAME_TEXT)
                    .text_color(look.text)
                    .child(query),
            )
            .child(
                div()
                    .id("mcp-picker-back")
                    .debug_selector(|| "mcp-picker-back".to_owned())
                    .named(Role::Button, BACK)
                    .reachable(minicode_outline(&look))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(BACK_SIDE))
                    .rounded(RADIUS_DESKTOP.sm)
                    .cursor_pointer()
                    .tooltip(tooltip(BACK))
                    .hover(move |style| style.bg(look.fill_hover))
                    .on_click(cx.listener(|menus, _, window, cx| {
                        menus.close_mcp(true, cx);
                        if let Some(focus) = menus.take_focus() {
                            window.focus(&focus, cx);
                        }
                    }))
                    .child(Icon::new(
                        HugeIcon::ChevronDown,
                        px(BACK_ICON),
                        look.text_tertiary,
                    )),
            );
        let manage = div()
            .id("mcp-picker-manage")
            .debug_selector(|| "mcp-picker-manage".to_owned())
            .named(Role::Button, MANAGE_MCP)
            .reachable(minicode_outline(&look))
            .relative()
            .flex()
            .items_center()
            .gap(px(8.))
            .w_full()
            .border_t_1()
            .border_color(look.stroke_control)
            .px(px(12.))
            .py(px(8.))
            .text_step(NOTE_TEXT)
            .text_color(look.text_tertiary)
            .cursor_pointer()
            .hover(move |style| style.bg(look.fill_subtle).text_color(look.text))
            .on_click(cx.listener(|menus, _, _, cx| menus.manage_mcp(cx)))
            .child(Icon::new(HugeIcon::Settings, px(ICON), look.text_tertiary))
            .child(MANAGE_MCP);
        surface(MCP_PICKER, cx)
            .shadow(vec![SHADOW_PANEL])
            .on_mouse_down_out(cx.listener(|menus, _, _, cx| menus.close_mcp(false, cx)))
            .child(header)
            .child(
                div()
                    .id("mcp-picker-list")
                    .named(Role::ListBox, MCP_LIST)
                    .relative()
                    .max_h(px(LIST_MAX).min(window.viewport_size().height * LIST_VIEWPORT))
                    .overflow_y_scroll()
                    .p(px(4.))
                    .child(body),
            )
            .child(manage)
            .into_any_element()
    }
}
