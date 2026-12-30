use crate::machine::Machine;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};
use minicode_app_client::rules::{
    catalog::{PickerKind, SkillCatalog, merge_catalog},
    mcp::{McpStatusTone, mcp_server_key, mcp_server_status},
};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::{
    HarnessId,
    backend::{BackendDescribe, NoParams},
    context::{McpCwdParams, McpRefresh, McpServers, McpTopic, SkillsTopic, SkillsTopicParams},
    workspace::{FileParams, FilesReadText},
};
use minicode_ui::focus::ButtonStop;
use minicode_ui::icon::HugeIcon;
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
#[cfg(test)]
#[path = "tools_tests.rs"]
pub(crate) mod tests;

#[path = "skill_rows.rs"]
mod skill_rows;

use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{LEADING_NONE, PX_10_5, PX_11, PX_12, PX_13, TypeScaled};
use minicode_ui::{Button, Field, FieldEvent, FieldKind, IconButton};
use std::rc::Rc;

#[derive(Default)]
struct McpSnapshots(
    std::collections::HashMap<
        (minicode_connection::machines::MachineId, Option<String>),
        McpServers,
    >,
);
impl gpui::Global for McpSnapshots {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mcp,
    Skills,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageEdge {
    Lead,
    Trail,
}

pub type PageSlot = Rc<dyn Fn(PageEdge, &mut Window, &mut App) -> Option<AnyElement>>;

pub struct Tools {
    pub(in crate::settings) reveal: crate::settings::search::Reveal,
    pub(in crate::settings) page: Option<PageSlot>,
    listed: minicode_ui::list::RowList<skill_rows::SkillKey>,
    shown: Vec<skill_rows::SkillRow>,
    filtered: Vec<minicode_app_client::rules::catalog::PickerSkill>,
    groups: Vec<String>,
    listed_for: Option<u64>,
    machine: Machine,
    kind: Kind,
    cwd: Option<String>,
    cache_cwd: Option<String>,
    project_id: Option<String>,
    skills: Option<SkillCatalog>,
    servers: Option<McpServers>,
    error: Option<String>,
    refreshing: bool,
    online: bool,
    query: Entity<Field>,
    provider: String,
    opened: Option<String>,
    text: Option<Result<String, String>>,
    read_generation: u64,
    watch_generation: u64,
    focus: minicode_ui::modal::ModalFocus,
    _feed: Option<Task<()>>,
    _work: Option<Task<()>>,
    _query: Subscription,
    _status: Subscription,
}

impl Tools {
    fn list_state(&self, icon: HugeIcon, title: &'static str, cx: &Context<Self>) -> gpui::Div {
        let look = minicode_ui::theme(cx);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .rounded(minicode_theme::RADIUS_DESKTOP.lg)
            .border_1()
            .border_color(look.stroke_control)
            .bg(look.fill_subtle)
            .px_4()
            .py_8()
            .child(minicode_ui::Icon::new(icon, px(28.), look.text_faint))
            .child(
                div()
                    .mt_1()
                    .text_step(PX_13)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(look.text_secondary)
                    .child(title),
            )
            .when_some(self.error.clone(), |body, error| {
                body.child(
                    div()
                        .max_w(px(448.))
                        .text_step(PX_12)
                        .text_color(look.text_tertiary)
                        .child(error),
                )
                .child(
                    Button::secondary("retry-settings-tools", "Retry")
                        .disabled(!super::online(&self.machine, cx) || self.refreshing)
                        .on_click(cx.listener(|page, _, _, cx| page.refresh(cx))),
                )
            })
    }

    #[cfg(test)]
    pub(crate) fn show_skills(&mut self, catalog: SkillCatalog, cx: &mut Context<Self>) {
        self._feed = None;
        self.skills = Some(catalog);
        cx.notify();
    }

    pub fn new(
        machine: Machine,
        kind: Kind,
        cwd: Option<String>,
        project_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Filter skills");
            field.set_placeholder("Filter skills", cx);
            field
        });
        let edited = cx.subscribe(&query, |_, _, _: &FieldEvent, cx| cx.notify());
        let online = super::online(&machine, cx);
        let status = cx.observe(&machine.machines, |page: &mut Self, _, cx| {
            let online = super::online(&page.machine, cx);
            let reconnect = online && !page.online;
            page.online = online;
            if reconnect {
                page.start(cx);
            }
            cx.notify();
        });
        let servers = if kind == Kind::Mcp {
            cx.default_global::<McpSnapshots>()
                .0
                .get(&(machine.id.clone(), cwd.clone()))
                .cloned()
        } else {
            None
        };
        let mut page = Self {
            reveal: Default::default(),
            page: None,
            listed: skill_rows::skill_list(),
            shown: Vec::new(),
            filtered: Vec::new(),
            groups: Vec::new(),
            listed_for: None,
            machine,
            kind,
            cache_cwd: cwd.clone(),
            cwd,
            project_id,
            skills: None,
            servers,
            error: None,
            refreshing: false,
            online,
            query,
            provider: "all".into(),
            opened: None,
            text: None,
            read_generation: 0,
            watch_generation: 0,
            focus: minicode_ui::modal::ModalFocus::new(cx),
            _feed: None,
            _work: None,
            _query: edited,
            _status: status,
        };
        page.start(cx);
        page
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        if self.kind == Kind::Mcp && self.cwd.is_none() {
            let request = self.machine.request::<BackendDescribe>(NoParams {}, cx);
            self._work = Some(cx.spawn(async move |page, cx| {
                let result = request.await;
                let _ = page.update(cx, |page, cx| {
                    match result {
                        Ok(description) => {
                            page.cwd = Some(description.home_dir);
                            page.watch(cx);
                        }
                        Err(error) => page.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            }));
        } else {
            self.watch(cx);
        }
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.watch_generation += 1;
        let generation = self.watch_generation;
        if self.kind == Kind::Mcp {
            let Some(cwd) = self.cwd.clone() else {
                return;
            };
            let subscribed = self.machine.subscribe::<McpTopic>(McpCwdParams { cwd }, cx);
            self._feed = Some(cx.spawn(async move |page, cx| {
                let mut feed = match subscribed {
                    Ok(feed) => feed,
                    Err(error) => {
                        let _ = page.update(cx, |page, cx| {
                            page.error = Some(error.to_string());
                            cx.notify();
                        });
                        return;
                    }
                };
                while let Some(step) = feed.next().await {
                    if page
                        .update(cx, |page, cx| {
                            match step {
                                Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                    cx.default_global::<McpSnapshots>().0.insert(
                                        (page.machine.id.clone(), page.cache_cwd.clone()),
                                        data.clone(),
                                    );
                                    page.servers = Some(data);
                                    page.error = None;
                                }
                                Err(error) => page.error = Some(error.to_string()),
                                Ok(_) => {
                                    page.error =
                                        Some("MCP updates ended. Refresh to reconnect.".into())
                                }
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }));
        } else {
            let subscribed = self.machine.subscribe::<SkillsTopic>(
                SkillsTopicParams {
                    project_id: self.project_id.clone(),
                },
                cx,
            );
            self._feed = Some(cx.spawn(async move |page, cx| {
                let mut feed = match subscribed {
                    Ok(feed) => feed,
                    Err(error) => {
                        let _ = page.update(cx, |page, cx| {
                            if page.watch_generation != generation {
                                return;
                            }
                            page.refreshing = false;
                            page.error = Some(error.to_string());
                            cx.notify();
                        });
                        return;
                    }
                };
                while let Some(step) = feed.next().await {
                    if page
                        .update(cx, |page, cx| {
                            if page.watch_generation != generation {
                                return;
                            }
                            let rescanned = std::mem::take(&mut page.refreshing);
                            match step {
                                Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                    page.skills = Some(merge_catalog(&data));
                                    page.error = None;
                                    if rescanned {
                                        super::skills_changes::publish(
                                            page.machine.id.clone(),
                                            page.project_id.clone(),
                                            cx,
                                        );
                                    }
                                }
                                Err(error) => page.error = Some(error.to_string()),
                                Ok(_) => {
                                    page.error =
                                        Some("Skill updates ended. Rescan to reconnect.".into())
                                }
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }));
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !super::online(&self.machine, cx) || self.refreshing {
            return;
        }
        if self.kind == Kind::Skills {
            self.refreshing = true;
            self.watch(cx);
            return;
        }
        let Some(cwd) = self.cwd.clone() else {
            self.start(cx);
            return;
        };
        self.refreshing = true;
        let request = self.machine.request::<McpRefresh>(McpCwdParams { cwd }, cx);
        self._work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.refreshing = false;
                page.error = result.err().map(|error| error.to_string());
                if page.error.is_none() {
                    page.watch(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_skill(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if !super::online(&self.machine, cx) {
            return;
        }
        self.read_generation += 1;
        let generation = self.read_generation;
        self.opened = Some(path.clone());
        self.text = None;
        self.focus.focus(window, cx);
        let request = self
            .machine
            .request::<FilesReadText>(FileParams { path }, cx);
        self._work = Some(cx.spawn(async move |page, cx| {
            let result = request
                .await
                .map(|file| file.content)
                .map_err(|error| error.to_string());
            let _ = page.update(cx, |page, cx| {
                if page.read_generation == generation && page.opened.is_some() {
                    page.text = Some(result);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn dialog(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let opened = self.opened.as_ref()?;
        let look = *minicode_ui::theme(cx);
        let title;
        let mut body = div()
            .flex()
            .flex_col()
            .gap_4()
            .max_h(px(640.))
            .id("settings-tool-dialog-content")
            .overflow_y_scroll()
            .p_4();
        if self.kind == Kind::Mcp {
            let listing = self.servers.as_ref()?;
            let server = listing
                .servers
                .iter()
                .find(|server| mcp_server_key(&server.connection) == *opened)?;
            title = server.connection.name.clone();
            let status = mcp_server_status(server, listing);
            for (label, value) in [
                ("Provider", server.connection.provider.to_string()),
                ("Scope", server.connection.scope.clone()),
                ("Transport", server.connection.transport.clone()),
                ("Status", status.label.into()),
                ("Config file", server.connection.config_path.clone()),
                ("Details", status.detail.unwrap_or_default()),
            ] {
                if !value.is_empty() {
                    body = body.child(detail(label, value, cx));
                }
            }
            if server.connection.provider.as_str() == "claude" {
                if let Some(at) = listing.checked_at {
                    let tz = jiff::tz::TimeZone::system();
                    let dates = minicode_app_core::clock::system_dates();
                    body = body.child(detail(
                        "Checked",
                        minicode_app_client::rules::time::format_day_time(
                            at,
                            jiff::Timestamp::now().as_millisecond(),
                            crate::settings::accounts::usage_clock(cx),
                            &tz,
                            &*dates,
                        ),
                        cx,
                    ));
                }
                if let Some(error) = &listing.health_error {
                    body = body.child(detail("Last check failed", error.clone(), cx));
                }
            }
        } else {
            let skill = self.skills.as_ref()?.skills.iter().find(
                |skill| matches!(&skill.kind, PickerKind::File { path, .. } if path == opened),
            )?;
            title = skill.name.clone();
            body = match &self.text {
                None => body.child("Loading…"),
                Some(Err(error)) => {
                    let path = opened.clone();
                    body.child(super::error(error.clone(), cx)).child(
                        Button::secondary("retry-skill-read", "Retry").on_click(cx.listener(
                            move |page, _, window, cx| page.open_skill(path.clone(), window, cx),
                        )),
                    )
                }
                Some(Ok(text)) => {
                    use minicode_app_client::rules::skill_document::{
                        Header, skill_document, unread_header_markdown,
                    };
                    let document = skill_document(text);
                    match document.header {
                        Some(Header::Parsed { description, tags }) => {
                            if !description.is_empty() {
                                body = body.child(markdown(
                                    "skill-description",
                                    &description,
                                    &look,
                                    cx,
                                ));
                            }
                            if !tags.is_empty() {
                                body = body.child(div().flex().flex_wrap().gap_1p5().children(
                                    tags.into_iter().map(|tag| {
                                        div()
                                            .rounded(minicode_theme::RADIUS_DESKTOP.xs)
                                            .border_1()
                                            .border_color(look.stroke_control)
                                            .px_1p5()
                                            .text_step(PX_11)
                                            .text_color(look.text_tertiary)
                                            .child(tag)
                                    }),
                                ));
                            }
                            body.child(markdown("skill-document", &document.body, &look, cx))
                        }
                        Some(Header::Source { source }) => body.child(markdown(
                            "skill-document",
                            &unread_header_markdown(&source, &document.body),
                            &look,
                            cx,
                        )),
                        None => body.child(markdown("skill-document", &document.body, &look, cx)),
                    }
                }
            };
        }
        let weak = cx.weak_entity();
        Some(
            StepDialog::new(
                "settings-tool-dialog",
                title,
                Vec::new(),
                0,
                DialogLook::minicode(&look, 1.),
                Modal {
                    id: "settings-tool-dialog".into(),
                    scrim: look.scrim,
                    ease: minicode_theme::MOTION.ease,
                    blur: None,
                    motion: Motion::Lift,
                    phase: Phase::Entering,
                    opening: 0,
                },
                &self.focus,
                move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        page.opened = None;
                        page.read_generation += 1;
                        cx.notify();
                    });
                },
            )
            .child(body)
            .into_any_element(),
        )
    }
}

fn detail(label: &'static str, value: String, cx: &gpui::App) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .text_step(PX_13)
        .child(
            div()
                .text_step(PX_12)
                .text_color(minicode_ui::theme(cx).text_tertiary)
                .child(label),
        )
        .child(value)
}

fn markdown(
    id: &'static str,
    text: &str,
    look: &minicode_theme::Theme,
    cx: &App,
) -> minicode_ui::markdown::Markdown {
    let document = minicode_markdown::Document::with_hard_breaks(text);
    minicode_ui::markdown::Markdown::new(
        id,
        document.blocks().to_vec(),
        Rc::new(minicode_ui::markdown::MarkdownLook::minicode(
            look,
            minicode_ui::font::mono_family(cx),
        )),
    )
}

impl Render for Tools {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.kind == Kind::Skills {
            return self.render_skills(cx);
        }
        let look = *minicode_ui::theme(cx);
        let online = super::online(&self.machine, cx);
        let held = self.skills.is_some() || self.servers.is_some();
        let mut page =
            div().flex().flex_col().gap_6().children(
                super::state_text(&self.machine, held, cx).map(|state| div().child(state)),
            );
        let refresh = IconButton::new(
            "refresh-settings-tools",
            HugeIcon::RefreshCw,
            px(14.),
            "Refresh MCP servers",
        )
        .disabled(!online || self.refreshing)
        .loading(self.refreshing)
        .on_click(cx.listener(|page, _, _, cx| page.refresh(cx)));
        let present: Vec<_> = minicode_app_client::rules::models::HARNESSES
            .into_iter()
            .filter(|provider| {
                self.servers.as_ref().is_some_and(|listing| {
                    listing
                        .servers
                        .iter()
                        .any(|server| server.connection.provider.as_str() == *provider)
                })
            })
            .collect();
        let active = if self.provider != "all" && !present.contains(&self.provider.as_str()) {
            "all"
        } else {
            &self.provider
        };
        let mut filters = div()
            .id("mcp-provider-filter")
            .named(gpui::Role::Group, "Filter MCP servers by CLI")
            .flex()
            .flex_wrap()
            .gap(px(2.))
            .p(px(2.))
            .rounded(minicode_theme::RADIUS_DESKTOP.sm)
            .border_1()
            .border_color(look.stroke_control);
        for provider in std::iter::once("all").chain(present.iter().copied()) {
            let label: SharedString = if provider == "all" {
                "All".into()
            } else {
                minicode_app_client::rules::accounts::harness_title_text(provider).into()
            };
            let mark = if provider == "all" {
                minicode_ui::icon::Icon::new(HugeIcon::Globe, px(14.), look.text_tertiary)
                    .into_any_element()
            } else {
                minicode_ui::harness::harness_mark(
                    &HarnessId::new(provider),
                    px(14.),
                    look.text_tertiary,
                )
                .into_any_element()
            };
            let selected = provider == active;
            let id = provider.to_owned();
            let keyboard = id.clone();
            filters = filters.child(
                div()
                    .id(SharedString::from(format!("mcp-filter-{provider}")))
                    .button_stop()
                    .cursor_pointer()
                    .named(gpui::Role::Button, label.clone())
                    .aria_selected(selected)
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .rounded(minicode_theme::RADIUS_DESKTOP.xs)
                    .px(px(10.))
                    .py_1()
                    .text_step(PX_12)
                    .text_color(if selected {
                        look.text
                    } else {
                        look.text_tertiary
                    })
                    .map(|row| {
                        if selected {
                            row.bg(look.fill_selected)
                        } else {
                            let hover_ink = look.text;
                            row.hover(move |row| row.text_color(hover_ink))
                        }
                    })
                    .child(mark)
                    .child(label)
                    .on_key_down(cx.listener(move |page, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            page.provider = keyboard.clone();
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.provider = id.clone();
                        cx.notify();
                    })),
            );
        }
        page = page.when(
            self.servers
                .as_ref()
                .is_some_and(|listing| !listing.servers.is_empty()),
            |page| {
                page.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(filters)
                        .child(refresh),
                )
            },
        );
        if let Some(listing) = &self.servers {
            if listing.servers.is_empty() {
                page = page.child(self.list_state(
                    if self.error.is_some() {
                        HugeIcon::Alien
                    } else {
                        HugeIcon::McpServer
                    },
                    if self.error.is_some() {
                        "The MCP servers phoned home"
                    } else {
                        "No MCP servers"
                    },
                    cx,
                ));
            }
            for provider in present
                .into_iter()
                .filter(|provider| active == "all" || *provider == active)
            {
                let mut group = div().flex().flex_col().gap(px(10.));
                if active == "all" {
                    group = group.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_step(PX_13)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(minicode_ui::harness::harness_mark(
                                &HarnessId::new(provider),
                                px(14.),
                                look.text,
                            ))
                            .child(minicode_app_client::rules::accounts::harness_title_text(
                                provider,
                            )),
                    );
                }
                let mut rows = div()
                    .overflow_hidden()
                    .rounded(minicode_theme::RADIUS_DESKTOP.lg)
                    .border_1()
                    .border_color(look.stroke_control)
                    .bg(look.fill_subtle);
                for (index, server) in listing
                    .servers
                    .iter()
                    .filter(|server| server.connection.provider.as_str() == provider)
                    .enumerate()
                {
                    let status = mcp_server_status(server, listing);
                    let (fill, ink, dot) = match status.tone {
                        McpStatusTone::Ok => (look.done.opacity(0.12), look.done, look.done),
                        McpStatusTone::Attention => (look.needs_tint, look.needs, look.needs),
                        McpStatusTone::Failed => (look.failed_soft, look.failed, look.failed),
                        McpStatusTone::Neutral => {
                            (look.fill_hover, look.text_secondary, look.text_faint)
                        }
                    };
                    let key = mcp_server_key(&server.connection);
                    let keyboard = key.clone();
                    rows = rows.child(
                        div()
                            .id(SharedString::from(key.clone()))
                            .button_stop()
                            .cursor_pointer()
                            .named(
                                gpui::Role::Button,
                                format!("{}, {}", server.connection.name, status.label),
                            )
                            .flex()
                            .items_center()
                            .gap_4()
                            .px_4()
                            .py_3()
                            .when(index > 0, |row| row.border_t_1())
                            .border_color(look.stroke_separator)
                            .hover(|row| row.bg(look.fill_subtle))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_step(PX_13)
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .child(server.connection.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .mt(px(2.))
                                            .truncate()
                                            .text_step(PX_12)
                                            .text_color(look.text_tertiary)
                                            .child(format!(
                                                "{} · {}",
                                                server.connection.scope,
                                                server.connection.transport
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_none()
                                    .h(px(18.))
                                    .px(px(6.))
                                    .gap_1()
                                    .rounded(minicode_theme::RADIUS_DESKTOP.xs)
                                    .bg(fill)
                                    .text_step(PX_10_5.with_leading(LEADING_NONE))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(ink)
                                    .child(div().size(px(6.)).flex_none().rounded_full().bg(dot))
                                    .child(status.label),
                            )
                            .on_key_down(cx.listener(
                                move |page, event: &gpui::KeyDownEvent, window, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        page.opened = Some(keyboard.clone());
                                        page.focus.focus(window, cx);
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                },
                            ))
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.opened = Some(key.clone());
                                page.focus.focus(window, cx);
                                cx.notify();
                            })),
                    );
                }
                page = page.child(group.child(rows));
            }
        } else {
            page = if self.error.is_some() {
                page.child(self.list_state(HugeIcon::Alien, "The MCP servers phoned home", cx))
            } else {
                page.child(
                    div()
                        .text_step(minicode_ui::type_scale::SM)
                        .text_color(look.text_tertiary)
                        .child("Checking servers…"),
                )
            };
        }
        let listed = self
            .servers
            .as_ref()
            .is_some_and(|listing| !listing.servers.is_empty());
        let page = page
            .when(listed, |page| {
                page.children(self.error.clone().map(|error| super::error(error, cx)))
            })
            .children(self.dialog(cx));
        self.reveal.control("mcp-servers", page, cx)
    }
}
