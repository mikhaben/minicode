pub mod actions;
pub mod badges;
pub mod card;
pub mod checks;
pub mod comments;
#[cfg(test)]
pub(crate) mod control_tests;
pub mod detail;
pub mod detail_rows;
pub mod detail_view;
pub mod discussion;
#[cfg(any(test, feature = "testing"))]
pub mod fixtures;
#[cfg(test)]
mod keyboard_detail_tests;
pub mod link_dialog;
pub mod linked_panel;
pub mod links;
pub mod list;
pub mod media;
pub mod menus;
pub mod mini_card;
pub mod overview;
pub mod pr;
pub mod read_cache;
mod reveal;
pub mod state;
pub mod update_notice;
pub mod visibility;
#[cfg(test)]
pub(crate) mod workspace_tests;

use std::collections::BTreeMap;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Global, Pixels,
    Subscription, Task, Window, prelude::*,
};
use jiff::tz::TimeZone;
use minicode_app_client::rules::inbox::{
    InboxSource, SeenEntry, SourceConnections, apply_filters, connectable_sources, default_filters,
    fetch_state, has_active_filters, is_unseen, item_key, list_cache_key, merge_pages,
    projects_for_rail, prune_filters, resolve_source, visible_sources,
};
use minicode_app_client::rules::paths::project_name;
use minicode_connection::minicode_protocol::ForgeId;
use minicode_connection::minicode_protocol::inbox::{
    InboxForgeParams, InboxItem, InboxKind, InboxList, InboxListGet, InboxListParams, InboxProject,
    InboxQuery, InboxStatus,
};
use minicode_connection::minicode_protocol::sessions::WorkItemKind;
use minicode_connection::minicode_protocol::settings::{
    InboxFilters, InboxScope, SettingKey, SettingsSet, SettingsSetParams,
};
use minicode_ui::list::RowList;
use minicode_ui::{AnchorSlot, Field, FieldEvent, FieldKind};

use crate::inbox::state::{InboxState, InboxStateEvent};
use minicode_app_client::rules::appearance::ProjectMark;

pub const FILTERS_KEY: &str = "minicode.inboxFilters";
pub const SOURCE_KEY: &str = "minicode.inboxSource";
pub const CONNECTIONS_KEY: &str = "minicode.inboxConnections";
pub const SEARCH_PLACEHOLDER: &str = "Filter inbox";
pub const MIN_WIDTH: f32 = 240.;
pub const MAX_WIDTH: f32 = 420.;
pub const DEFAULT_WIDTH: f32 = 280.;

#[derive(Clone, Debug, PartialEq)]
pub struct InboxProjectRow {
    pub path: String,
    pub name: String,
    pub mark: ProjectMark,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub filters: InboxFilters,
    pub source: InboxSource,
    pub connections: SourceConnections,
}

impl Saved {
    pub fn read(get: impl Fn(&str) -> Option<String>) -> Saved {
        let flag = |value: &serde_json::Value, source: InboxSource| {
            value
                .get(source.as_str())
                .and_then(serde_json::Value::as_bool)
        };
        let connections = get(CONNECTIONS_KEY)
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .map_or_else(SourceConnections::default, |value| SourceConnections {
                github: flag(&value, InboxSource::Github),
                gitlab: flag(&value, InboxSource::Gitlab),
            });
        Saved {
            filters: get(FILTERS_KEY)
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_else(default_filters),
            source: get(SOURCE_KEY)
                .as_deref()
                .and_then(InboxSource::parse)
                .unwrap_or(InboxSource::Github),
            connections,
        }
    }
}

pub fn connections_text(connections: SourceConnections) -> String {
    serde_json::json!({
        "github": connections.github,
        "gitlab": connections.gitlab,
    })
    .to_string()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InboxEvent {
    Close,
    Remember { key: &'static str, value: String },
    OpenIntegrations(InboxSource),
    Start(Box<InboxItem>),
    Ask(Box<InboxItem>),
    OpenSession(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Filter,
    Connect,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct LaterPages {
    key: String,
    items: Vec<InboxItem>,
    next: BTreeMap<String, String>,
    capped: BTreeMap<String, String>,
    error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ListWidth(f32);

impl Global for ListWidth {}

pub struct Inbox {
    state: Entity<InboxState>,
    projects: Vec<InboxProjectRow>,
    cwd: String,
    search: Entity<Field>,
    items: Vec<InboxItem>,
    loading: bool,
    revalidating: bool,
    list_error: Option<String>,
    read_error: Option<String>,
    errors: BTreeMap<String, String>,
    capped: BTreeMap<String, String>,
    next: BTreeMap<String, String>,
    later: Option<LaterPages>,
    loading_more: bool,
    shown_key: Option<String>,
    marking_all: bool,
    selected: Option<String>,
    filters: InboxFilters,
    connections: SourceConnections,
    source: InboxSource,
    menu: Option<Menu>,
    filter_anchor: AnchorSlot,
    connect_anchor: AnchorSlot,
    width: f32,
    resizing: Option<(Pixels, f32)>,
    list: RowList<String>,
    detail: Option<(String, Entity<crate::inbox::detail::InboxDetail>)>,
    _detail_events: Option<Subscription>,
    linked_sessions: Vec<links::LinkedSession>,
    discussion_open: bool,
    discussion: Option<links::DiscussionSlot>,
    reveal: reveal::Reveal,
    focus: FocusHandle,
    list_task: Option<Task<()>>,
    more_task: Option<Task<()>>,
    mark_task: Option<Task<()>>,
    _status: Task<()>,
    _subscriptions: Vec<Subscription>,
    polling: bool,
    pub title_inset: f32,
}

impl EventEmitter<InboxEvent> for Inbox {}

impl Focusable for Inbox {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Inbox {
    pub fn new(
        state: Entity<InboxState>,
        projects: Vec<InboxProjectRow>,
        cwd: String,
        saved: Saved,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label(SEARCH_PLACEHOLDER);
            field.set_placeholder(SEARCH_PLACEHOLDER, cx);
            field
        });
        let searched = cx.subscribe(&search, |inbox, _, event: &FieldEvent, cx| {
            if *event == FieldEvent::Changed {
                inbox.list = list::card_list();
                cx.notify();
            }
        });
        let polled = cx.subscribe(
            &state,
            |inbox, _, event: &InboxStateEvent, cx| match event {
                InboxStateEvent::Polled => inbox.read_list(false, true, cx),
                InboxStateEvent::ThreadsRead(ids) => inbox.clear_unread(ids, cx),
            },
        );
        let observed = cx.observe(&state, |_, _, cx| cx.notify());
        let source = resolve_source(saved.source, saved.connections);
        let width = cx
            .try_global::<ListWidth>()
            .map_or(DEFAULT_WIDTH, |width| width.0);
        let mut inbox = Self {
            title_inset: 0.,
            state,
            projects,
            cwd,
            search,
            items: Vec::new(),
            loading: true,
            revalidating: false,
            list_error: None,
            read_error: None,
            errors: BTreeMap::new(),
            capped: BTreeMap::new(),
            next: BTreeMap::new(),
            later: None,
            loading_more: false,
            shown_key: None,
            marking_all: false,
            selected: None,
            filters: saved.filters,
            connections: saved.connections,
            source,
            menu: None,
            filter_anchor: AnchorSlot::default(),
            connect_anchor: AnchorSlot::default(),
            width,
            resizing: None,
            list: list::card_list(),
            detail: None,
            _detail_events: None,
            linked_sessions: Vec::new(),
            discussion_open: false,
            discussion: None,
            reveal: reveal::Reveal::default(),
            focus: cx.focus_handle(),
            list_task: None,
            more_task: None,
            mark_task: None,
            _status: Task::ready(()),
            _subscriptions: vec![searched, polled, observed],
            polling: true,
        };
        inbox.filters = inbox.active_filters();
        cx.emit(InboxEvent::Remember {
            key: SOURCE_KEY,
            value: source.as_str().to_owned(),
        });
        inbox._status = inbox.read_connections(cx);
        inbox.share_scope(cx);
        inbox.read_list(false, false, cx);
        inbox
    }

    pub fn state(&self) -> &Entity<InboxState> {
        &self.state
    }

    pub fn search(&self) -> &Entity<Field> {
        &self.search
    }

    pub fn source(&self) -> InboxSource {
        self.source
    }

    pub fn filters(&self) -> &InboxFilters {
        &self.filters
    }

    pub fn connections(&self) -> SourceConnections {
        self.connections
    }

    pub fn menu(&self) -> Option<Menu> {
        self.menu
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn list_error(&self) -> Option<&str> {
        self.list_error.as_deref()
    }

    pub fn read_error(&self) -> Option<&str> {
        self.read_error.as_deref()
    }

    pub fn projects(&self) -> &[InboxProjectRow] {
        &self.projects
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    fn project_paths(&self) -> Vec<String> {
        projects_for_rail(
            &self
                .projects
                .iter()
                .map(|project| project.path.clone())
                .collect::<Vec<_>>(),
            &self.cwd,
        )
    }

    fn active_filters(&self) -> InboxFilters {
        prune_filters(
            &self.filters,
            self.projects.iter().map(|project| project.path.as_str()),
        )
    }

    fn list_key(&self) -> String {
        list_cache_key(
            &self.project_paths(),
            self.filters.assigned_to_me,
            fetch_state(&self.filters),
        )
    }

    fn pages(&self) -> Option<&LaterPages> {
        let key = self.list_key();
        self.later.as_ref().filter(|later| later.key == key)
    }

    pub fn listed(&self) -> Vec<InboxItem> {
        match self.pages() {
            Some(pages) => merge_pages(&self.items, &pages.items),
            None => self.items.clone(),
        }
    }

    pub fn source_available(&self) -> bool {
        visible_sources(self.connections).contains(&self.source)
    }

    pub fn visible(&self, cx: &App) -> Vec<InboxItem> {
        #[cfg(any(test, feature = "testing"))]
        gpui::frame_stats::count("inbox visible lists built");
        if !self.source_available() {
            return Vec::new();
        }
        let merged;
        let listed = match self.pages() {
            Some(pages) => {
                merged = merge_pages(&self.items, &pages.items);
                merged.as_slice()
            }
            None => self.items.as_slice(),
        };
        let query = self.search.read(cx).text().to_owned();
        let now = jiff::Timestamp::now().as_millisecond();
        let visible = apply_filters(
            listed,
            &self.filters,
            &query,
            now,
            &TimeZone::system(),
            Some(self.source),
        )
        .into_iter()
        .cloned()
        .collect();
        self.reveal.shown(self.source, listed, visible)
    }

    pub fn selected(&self, visible: &[InboxItem]) -> Option<InboxItem> {
        visible
            .iter()
            .find(|item| self.selected.as_deref() == Some(item_key(item).as_str()))
            .or_else(|| visible.first())
            .cloned()
    }

    pub fn is_unseen(&self, item: &InboxItem, cx: &App) -> bool {
        let state = self.state.read(cx);
        is_unseen(
            &SeenEntry::of(item),
            &state.snapshot().seen,
            state.marking(),
        )
    }

    fn source_entries(&self) -> Vec<SeenEntry> {
        if !self.source_available() {
            return Vec::new();
        }
        self.listed()
            .iter()
            .filter(|item| item.provider.as_str() == self.source.as_str())
            .map(SeenEntry::of)
            .collect()
    }

    pub fn source_has_unseen(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        self.source_entries()
            .iter()
            .any(|entry| is_unseen(entry, &state.snapshot().seen, state.marking()))
    }

    pub fn source_next(&self) -> Option<String> {
        if !self.source_available() {
            return None;
        }
        let next = self.pages().map_or(&self.next, |pages| &pages.next);
        next.get(self.source.as_str()).cloned()
    }

    pub fn source_capped(&self) -> Option<String> {
        if !self.source_available() || self.source_next().is_some() {
            return None;
        }
        let capped = self.pages().map_or(&self.capped, |pages| &pages.capped);
        capped.get(self.source.as_str()).cloned()
    }

    pub fn pages_error(&self) -> Option<String> {
        self.pages().and_then(|pages| pages.error.clone())
    }

    pub fn source_error(&self) -> Option<&str> {
        self.errors.get(self.source.as_str()).map(String::as_str)
    }

    pub fn errors(&self) -> &BTreeMap<String, String> {
        &self.errors
    }

    pub fn has_items(&self) -> bool {
        !self.items.is_empty()
    }

    pub fn has_projects(&self) -> bool {
        !self.project_paths().is_empty()
    }

    pub fn filters_active(&self) -> bool {
        has_active_filters(&self.filters)
    }

    pub fn busy(&self) -> bool {
        self.loading || self.revalidating
    }

    pub fn loading_more(&self) -> bool {
        self.loading_more
    }

    pub fn marking_all(&self) -> bool {
        self.marking_all
    }

    fn read_connections(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let machine = self.state.read(cx).machine().clone();
        let reads = InboxSource::ALL.map(|source| {
            (
                source,
                machine.request::<InboxStatus>(
                    InboxForgeParams {
                        provider: ForgeId::new(source.as_str()),
                    },
                    cx,
                ),
            )
        });
        cx.spawn(async move |inbox, cx| {
            let mut answers = Vec::new();
            for (source, read) in reads {
                answers.push((source, read.await.ok().map(|status| status.connected)));
            }
            let _ = inbox.update(cx, |inbox, cx| {
                for (source, connected) in answers {
                    if let Some(connected) = connected {
                        inbox.connections.set(source, Some(connected));
                    }
                }
                cx.emit(InboxEvent::Remember {
                    key: CONNECTIONS_KEY,
                    value: connections_text(inbox.connections),
                });
                let next = resolve_source(inbox.source, inbox.connections);
                if next != inbox.source {
                    inbox.set_source(next, cx);
                }
                cx.notify();
            });
        })
    }

    pub fn read_list(&mut self, force: bool, from_topic: bool, cx: &mut Context<Self>) {
        let key = self.list_key();
        if force {
            self.later = None;
        }
        let cached = self.state.read(cx).cached(&key).cloned();
        let fresh = self.state.read(cx).fresh(&key);
        if let Some(cached) = &cached {
            self.apply_list(cached.clone());
            self.loading = false;
            self.shown_key = Some(key.clone());
        }
        if !force && cached.is_some() && fresh {
            cx.notify();
            return;
        }
        let showing = self.shown_key.as_deref() == Some(key.as_str());
        if !showing {
            self.loading = true;
            self.errors.clear();
            self.capped.clear();
            self.next.clear();
        } else if !from_topic {
            self.revalidating = true;
        }
        let request = self.state.read(cx).machine().request::<InboxListGet>(
            InboxListParams {
                projects: self
                    .project_paths()
                    .into_iter()
                    .map(|path| InboxProject { path })
                    .collect(),
                query: self.query(),
                force: force.then_some(true),
                cursors: BTreeMap::new(),
            },
            cx,
        );
        self.list_task = Some(cx.spawn(async move |inbox, cx| {
            let answer = request.await;
            let _ = inbox.update(cx, |inbox, cx| {
                match answer {
                    Ok(list) => {
                        let list = supported(list);
                        inbox
                            .state
                            .update(cx, |state, _| state.remember(key.clone(), list.clone()));
                        inbox.apply_list(list);
                        inbox.list_error = None;
                        inbox.shown_key = Some(key);
                    }
                    Err(error) => {
                        let message = error.to_string();
                        if showing {
                            inbox.list_error = Some(format!("Could not refresh: {message}"));
                        } else {
                            inbox.items.clear();
                            inbox.errors = InboxSource::ALL
                                .into_iter()
                                .map(|source| (source.as_str().to_owned(), message.clone()))
                                .collect();
                        }
                    }
                }
                inbox.loading = false;
                inbox.revalidating = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn query(&self) -> InboxQuery {
        InboxQuery {
            assigned_to_me: self.filters.assigned_to_me,
            state: fetch_state(&self.filters),
            search: String::new(),
            review_requested: false,
        }
    }

    fn apply_list(&mut self, list: InboxList) {
        self.items = list.items;
        self.errors = list.errors;
        self.capped = list.capped;
        self.next = list.next;
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.read_list(true, false, cx);
        if let Some((_, detail)) = &self.detail {
            detail.update(cx, |detail, cx| detail.reload(cx));
        }
    }

    pub fn detail(&self) -> Option<&Entity<crate::inbox::detail::InboxDetail>> {
        self.detail.as_ref().map(|(_, detail)| detail)
    }

    pub(super) fn sync_detail(
        &mut self,
        selected: Option<&InboxItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = selected else {
            self.detail = None;
            self.discussion = None;
            return;
        };
        let key = item_key(item);
        match &self.detail {
            Some((shown, detail)) if *shown == key => {
                if detail.read(cx).item() != item {
                    let item = item.clone();
                    detail.update(cx, |detail, cx| detail.set_item(item, cx));
                }
            }
            _ => {
                self.mount_detail(key, item.clone(), window, cx);
                self.follow_discussion(item, cx);
            }
        }
    }

    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(cursor) = self.source_next() else {
            return;
        };
        if self.loading_more {
            return;
        }
        let key = self.list_key();
        let base = self.pages().cloned().unwrap_or_else(|| LaterPages {
            key: key.clone(),
            items: Vec::new(),
            next: self.next.clone(),
            capped: self.capped.clone(),
            error: None,
        });
        let source = self.source;
        let request = self.state.read(cx).machine().request::<InboxListGet>(
            InboxListParams {
                projects: self
                    .project_paths()
                    .into_iter()
                    .map(|path| InboxProject { path })
                    .collect(),
                query: self.query(),
                force: None,
                cursors: BTreeMap::from([(source.as_str().to_owned(), cursor)]),
            },
            cx,
        );
        self.loading_more = true;
        self.more_task = Some(cx.spawn(async move |inbox, cx| {
            let answer = request.await;
            let _ = inbox.update(cx, |inbox, cx| {
                inbox.loading_more = false;
                if inbox.list_key() != key {
                    cx.notify();
                    return;
                }
                let mut from = inbox.pages().cloned().unwrap_or(base);
                match answer.map(supported) {
                    Ok(answer) => match answer.errors.get(source.as_str()) {
                        Some(error) => from.error = Some(error.clone()),
                        None => {
                            match answer.next.get(source.as_str()) {
                                Some(next) => {
                                    from.next.insert(source.as_str().to_owned(), next.clone());
                                }
                                None => {
                                    from.next.remove(source.as_str());
                                }
                            }
                            from.items.extend(answer.items);
                            from.capped.extend(answer.capped);
                            from.error = None;
                        }
                    },
                    Err(error) => from.error = Some(error.to_string()),
                }
                inbox.later = Some(from);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn select(&mut self, item: &InboxItem, cx: &mut Context<Self>) {
        self.selected = Some(item_key(item));
        self.mark(vec![SeenEntry::of(item)], false, cx);
        cx.notify();
    }

    pub fn mark_all_read(&mut self, cx: &mut Context<Self>) {
        if self.marking_all {
            return;
        }
        self.marking_all = true;
        let entries = self.source_entries();
        self.mark(entries, true, cx);
        cx.notify();
    }

    fn mark(&mut self, entries: Vec<SeenEntry>, all: bool, cx: &mut Context<Self>) {
        let marked = self
            .state
            .update(cx, |state, cx| state.mark_read(entries, cx));
        let task = cx.spawn(async move |inbox, cx| {
            let (marked, error) = marked.await;
            let _ = inbox.update(cx, |inbox, cx| {
                if error.is_some() || !marked.is_empty() {
                    inbox.read_error = error;
                }
                if all {
                    inbox.marking_all = false;
                }
                cx.notify();
            });
        });
        if all {
            self.mark_task = Some(task);
        } else {
            task.detach();
        }
    }

    pub fn replace_item(&mut self, next: &InboxItem, cx: &mut Context<Self>) {
        let key = item_key(next);
        let replace = |item: &mut InboxItem| {
            if item_key(item) == key {
                *item = next.clone();
            }
        };
        self.items.iter_mut().for_each(replace);
        if let Some(later) = &mut self.later {
            later.items.iter_mut().for_each(replace);
        }
        self.state.update(cx, |state, _| {
            state.update_cached(|list| list.items.iter_mut().for_each(replace))
        });
        cx.notify();
    }

    fn clear_unread(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let read = |item: &mut InboxItem| {
            if item
                .notification_id
                .as_ref()
                .is_some_and(|id| ids.contains(id))
            {
                item.unread = Some(false);
                item.notification_id = None;
            }
        };
        self.items.iter_mut().for_each(read);
        if let Some(later) = &mut self.later {
            later.items.iter_mut().for_each(read);
        }
        cx.notify();
    }

    pub fn set_source(&mut self, source: InboxSource, cx: &mut Context<Self>) {
        self.source = source;
        self.list = list::card_list();
        cx.emit(InboxEvent::Remember {
            key: SOURCE_KEY,
            value: source.as_str().to_owned(),
        });
        cx.notify();
    }

    pub fn set_filters(&mut self, filters: InboxFilters, cx: &mut Context<Self>) {
        let refetch = filters.assigned_to_me != self.filters.assigned_to_me
            || fetch_state(&filters) != fetch_state(&self.filters);
        self.filters = prune_filters(
            &filters,
            self.projects.iter().map(|project| project.path.as_str()),
        );
        self.list = list::card_list();
        cx.emit(InboxEvent::Remember {
            key: FILTERS_KEY,
            value: serde_json::to_string(&self.filters).unwrap_or_default(),
        });
        self.share_scope(cx);
        if refetch {
            self.later = None;
            self.read_list(false, false, cx);
        }
        cx.notify();
    }

    pub fn toggle_kind(&mut self, kind: WorkItemKind, cx: &mut Context<Self>) {
        let mut filters = self.filters.clone();
        minicode_app_client::rules::inbox::toggle_kind(&mut filters, kind);
        self.set_filters(filters, cx);
    }

    pub fn toggle_project(&mut self, path: &str, cx: &mut Context<Self>) {
        let mut filters = self.filters.clone();
        minicode_app_client::rules::inbox::toggle_project(&mut filters, path);
        self.set_filters(filters, cx);
    }

    fn share_scope(&mut self, cx: &mut Context<Self>) {
        let local = |path: &str| path.starts_with('/');
        let mut projects = self
            .project_paths()
            .into_iter()
            .filter(|path| local(path))
            .collect::<Vec<_>>();
        projects.sort();
        let filters = InboxFilters {
            hidden_kinds: self
                .filters
                .hidden_kinds
                .iter()
                .copied()
                .filter(|kind| matches!(kind, WorkItemKind::Issue | WorkItemKind::Pr))
                .collect(),
            ..self.filters.clone()
        };
        let scope = InboxScope {
            projects,
            project: if local(&self.cwd) {
                self.cwd.clone()
            } else {
                String::new()
            },
            filters,
        };
        let Ok(value) = serde_json::to_value(&scope) else {
            return;
        };
        self.state
            .read(cx)
            .machine()
            .request::<SettingsSet>(
                SettingsSetParams {
                    key: SettingKey::InboxScope,
                    value,
                },
                cx,
            )
            .detach();
    }

    pub fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.menu = if self.menu == Some(menu) {
            None
        } else {
            Some(menu)
        };
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    pub fn escape(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
            return;
        }
        cx.emit(InboxEvent::Close);
    }

    pub fn connectable(&self) -> Vec<InboxSource> {
        connectable_sources(self.connections)
    }

    pub fn resize(&mut self, width: f32, window: &Window, cx: &mut Context<Self>) {
        let max = MAX_WIDTH.min((f32::from(window.viewport_size().width) * 0.5).round());
        self.width = width.round().clamp(MIN_WIDTH, MIN_WIDTH.max(max));
        cx.notify();
    }

    pub fn commit_width(&mut self, cx: &mut Context<Self>) {
        cx.set_global(ListWidth(self.width));
    }

    pub fn reset_width(&mut self, cx: &mut Context<Self>) {
        self.width = DEFAULT_WIDTH;
        self.commit_width(cx);
        cx.notify();
    }
}

fn supported(mut list: InboxList) -> InboxList {
    list.items
        .retain(|item| matches!(item.kind, InboxKind::Issue | InboxKind::Pr));
    list
}

pub fn project_rows(
    projects: impl IntoIterator<Item = (String, ProjectMark)>,
) -> Vec<InboxProjectRow> {
    let mut rows = projects
        .into_iter()
        .map(|(path, mark)| InboxProjectRow {
            name: project_name(&path).to_owned(),
            path,
            mark,
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| row.name.to_lowercase());
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_choices_read_back_and_fall_back_when_missing_or_malformed() {
        let mut filters = default_filters();
        filters.assigned_to_me = true;
        filters.hidden_kinds = vec![WorkItemKind::Pr];
        let stored = BTreeMap::from([
            (
                FILTERS_KEY,
                serde_json::to_string(&filters).expect("filters serialize"),
            ),
            (SOURCE_KEY, "gitlab".to_owned()),
            (
                CONNECTIONS_KEY,
                connections_text(SourceConnections {
                    github: Some(false),
                    gitlab: None,
                }),
            ),
        ]);
        let saved = Saved::read(|key| stored.get(key).cloned());
        assert_eq!(saved.filters, filters);
        assert_eq!(saved.source, InboxSource::Gitlab);
        assert_eq!(
            saved.connections,
            SourceConnections {
                github: Some(false),
                gitlab: None
            }
        );
        let broken = BTreeMap::from([
            (FILTERS_KEY, "{".to_owned()),
            (SOURCE_KEY, "bitbucket".to_owned()),
            (CONNECTIONS_KEY, "[]".to_owned()),
        ]);
        let saved = Saved::read(|key| broken.get(key).cloned());
        assert_eq!(saved.filters, default_filters());
        assert_eq!(saved.source, InboxSource::Github);
        assert_eq!(saved.connections, SourceConnections::default());
    }
}
