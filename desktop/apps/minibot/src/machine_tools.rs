use gpui::{App, AppContext, Context, Entity, IntoElement, Render, Task, Window, div, prelude::*};
use minicode_app_client::rules::mcp::McpStatusTone;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::context::{
    McpCwdParams, McpRefresh, McpServers, McpTopic, SkillList, SkillsTopic,
};
use minicode_connection::minicode_protocol::minibot::{MinibotProfile, MinibotProfileTopic};
use minicode_minibot_logic::rules::machine_tools::{
    connector_mark, connectors_health_note, engine_connector_rows, engine_skill_rows,
    skills_cut_short,
};
use minicode_theme::MiniTokens;
use minicode_ui::LucideIcon;

use crate::machines::{Feed, feed, is_online};
use crate::settings::cells::{
    Size, Status, Tone, actions, brand, button, cell, cell_text, end, group, note, status,
};
use crate::settings::{Page, Settings, ui};
use crate::states::{Mood, StateAction, StatePanel, rows_skeleton, state_panel};

const READING_ROWS: usize = 3;
const MARK: f32 = 30.;

pub enum Read<T> {
    Loading,
    Ready(T),
    Failed { message: String, last: Option<T> },
}

impl<T> Read<T> {
    fn held(&self) -> Option<&T> {
        match self {
            Read::Ready(value) => Some(value),
            Read::Failed { last, .. } => last.as_ref(),
            Read::Loading => None,
        }
    }

    fn error(&self) -> Option<&str> {
        match self {
            Read::Failed { message, .. } => Some(message),
            _ => None,
        }
    }

    fn fail(&mut self, message: String) {
        let last = match std::mem::replace(self, Read::Loading) {
            Read::Ready(value) => Some(value),
            Read::Failed { last, .. } => last,
            Read::Loading => None,
        };
        *self = Read::Failed { message, last };
    }
}

struct Sink {
    machines: Entity<Machines>,
    machine: MachineId,
}

pub struct Connectors {
    pub machine_name: String,
    pub engine: Option<HarnessId>,
    pub online: bool,
    pub read: Read<McpServers>,
    pub refreshing: bool,
    pub refresh_error: Option<String>,
    cwd: Option<String>,
    sink: Option<Sink>,
    feeds: Vec<Task<()>>,
    listing: Option<Task<()>>,
    generation: u64,
}

impl Connectors {
    pub fn new(machine_name: String) -> Self {
        Self {
            machine_name,
            engine: None,
            online: true,
            read: Read::Loading,
            refreshing: false,
            refresh_error: None,
            cwd: None,
            sink: None,
            feeds: Vec::new(),
            listing: None,
            generation: 0,
        }
    }

    fn connected(
        machines: Entity<Machines>,
        machine: MachineId,
        machine_name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut connectors = Self::new(machine_name);
        connectors.online = is_online(&machines, &machine, cx);
        cx.observe(&machines, |this: &mut Self, machines, cx| {
            if let Some(sink) = &this.sink {
                this.online = is_online(&machines, &sink.machine, cx);
                cx.notify();
            }
        })
        .detach();
        match feed::<MinibotProfileTopic, _, _>(
            &machines,
            &machine,
            Default::default(),
            cx,
            |this: &mut Self, step, cx| match step {
                Feed::Value(profile) => this.home(profile, cx),
                Feed::Failed(message) => this.read.fail(message),
            },
        ) {
            Ok(task) => connectors.feeds.push(task),
            Err(message) => connectors.read.fail(message),
        }
        connectors.sink = Some(Sink { machines, machine });
        connectors
    }

    fn home(&mut self, profile: MinibotProfile, cx: &mut Context<Self>) {
        let cwd = profile.home.map(|home| home.cwd);
        if cwd == self.cwd {
            return;
        }
        self.cwd = cwd.clone();
        self.listing = None;
        self.read = Read::Loading;
        self.refreshing = false;
        self.refresh_error = None;
        self.retry(cx);
    }

    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.listing = None;
        let generation = self.generation;
        let (Some(cwd), Some(sink)) = (self.cwd.clone(), &self.sink) else {
            return;
        };
        match feed::<McpTopic, _, _>(
            &sink.machines,
            &sink.machine,
            McpCwdParams { cwd },
            cx,
            move |this: &mut Self, step, _| {
                if this.generation != generation {
                    return;
                }
                match step {
                    Feed::Value(servers) => this.read = Read::Ready(servers),
                    Feed::Failed(message) => this.read.fail(message),
                }
            },
        ) {
            Ok(task) => self.listing = Some(task),
            Err(message) => self.read.fail(message),
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let (Some(cwd), Some(_)) = (self.cwd.clone(), &self.sink) else {
            return;
        };
        if self.refreshing || !self.online {
            return;
        }
        if matches!(self.read, Read::Failed { .. }) {
            self.retry(cx);
        }
        let generation = self.generation;
        let sink = self.sink.as_ref().expect("refresh has a connected sink");
        self.refreshing = true;
        self.refresh_error = None;
        let task =
            sink.machines
                .read(cx)
                .request::<McpRefresh>(&sink.machine, McpCwdParams { cwd }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _gone = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.refreshing = false;
                this.refresh_error = result.err().map(|error| error.to_string());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

pub struct Skills {
    pub machine_name: String,
    pub engine: Option<HarnessId>,
    pub online: bool,
    pub read: Read<SkillList>,
    sink: Option<Sink>,
    listing: Option<Task<()>>,
}

impl Skills {
    pub fn new(machine_name: String) -> Self {
        Self {
            machine_name,
            engine: None,
            online: true,
            read: Read::Loading,
            sink: None,
            listing: None,
        }
    }

    fn connected(
        machines: Entity<Machines>,
        machine: MachineId,
        machine_name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut skills = Self::new(machine_name);
        skills.online = is_online(&machines, &machine, cx);
        let watched = machine.clone();
        cx.observe(&machines, move |this: &mut Self, machines, cx| {
            this.online = is_online(&machines, &watched, cx);
            cx.notify();
        })
        .detach();
        skills.sink = Some(Sink { machines, machine });
        skills.retry(cx);
        skills
    }

    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.listing = None;
        let Some(sink) = &self.sink else {
            return;
        };
        match feed::<SkillsTopic, _, _>(
            &sink.machines,
            &sink.machine,
            Default::default(),
            cx,
            |this: &mut Self, step, _| match step {
                Feed::Value(list) => this.read = Read::Ready(list),
                Feed::Failed(message) => this.read.fail(message),
            },
        ) {
            Ok(task) => self.listing = Some(task),
            Err(message) => self.read.fail(message),
        }
    }
}

fn unlisted<T>(
    read: &Read<T>,
    online: bool,
    machine_name: &str,
    what: &'static str,
    look: &MiniTokens,
    retry: crate::states::Click,
) -> gpui::AnyElement {
    let panel = |mood, title: String, detail, badge, action| {
        state_panel(
            look,
            StatePanel {
                mood,
                title,
                detail,
                badge: Some(badge),
                action,
                secondary: None,
            },
        )
    };
    match read.error() {
        Some(message) => panel(
            Mood::Sad,
            format!("Couldn’t read {what}"),
            Some(message.to_owned()),
            LucideIcon::TriangleAlert,
            Some(StateAction {
                id: if what == "skills" {
                    "retry-skills"
                } else {
                    "retry-connectors"
                },
                label: "Try again",
                on_click: retry,
            }),
        ),
        None if !online => panel(
            Mood::Curious,
            format!("{machine_name} is offline"),
            None,
            LucideIcon::WifiOff,
            None,
        ),
        None => rows_skeleton(
            look,
            if what == "skills" {
                "skills-reading"
            } else {
                "connectors-reading"
            },
            format!("Loading {what} on {machine_name}"),
            READING_ROWS,
        ),
    }
}

fn notes<T>(read: &Read<T>, online: bool, machine_name: &str, look: &MiniTokens) -> Vec<gpui::Div> {
    let mut notes = Vec::new();
    if !online {
        notes.push(note(
            format!("{machine_name} is offline · last listed"),
            look,
        ));
    }
    if let Some(message) = read.error() {
        notes.push(note(message.to_owned(), look));
    }
    notes
}

fn tone_status(tone: McpStatusTone) -> Status {
    match tone {
        McpStatusTone::Ok => Status::Running,
        McpStatusTone::Attention | McpStatusTone::Failed => Status::Needs,
        McpStatusTone::Neutral => Status::Done,
    }
}

fn empty(title: &str, badge: LucideIcon, look: &MiniTokens) -> gpui::AnyElement {
    state_panel(
        look,
        StatePanel {
            mood: Mood::Empty,
            title: title.to_owned(),
            detail: None,
            badge: Some(badge),
            action: None,
            secondary: None,
        },
    )
}

impl Render for Connectors {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let Some(listing) = self.read.held() else {
            let page = cx.entity();
            return unlisted(
                &self.read,
                self.online,
                &self.machine_name,
                "connectors",
                &look,
                std::rc::Rc::new(move |_, cx| page.update(cx, |this, cx| this.retry(cx))),
            );
        };
        let engine = self.engine.as_ref();
        let rows = engine_connector_rows(listing, engine);
        let health = connectors_health_note(listing);
        let list = if rows.is_empty() {
            empty("No connectors", LucideIcon::Link, &look)
        } else {
            group(
                None,
                rows.into_iter().map(|connector| {
                    let mark = connector_mark(&connector, engine)
                        .map(|provider| brand(ui::mark(provider, look.ink, MARK), &look));
                    cell(
                        gpui::SharedString::from(format!("connector-{}", connector.key)),
                        &look,
                    )
                    .children(mark)
                    .child(cell_text(
                        connector.name.clone(),
                        Some(connector.detail.clone().into()),
                        &look,
                    ))
                    .child(end(&look).child(status(
                        connector.status.label,
                        tone_status(connector.status.tone),
                        &look,
                    )))
                }),
                &look,
            )
            .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_6()
            .children(notes(&self.read, self.online, &self.machine_name, &look))
            .children(health.map(|text| note(text, &look)))
            .children(
                self.refresh_error
                    .as_ref()
                    .map(|error| note(format!("Refresh failed: {error}"), &look)),
            )
            .child(list)
            .when(self.online, |page| {
                page.child(
                    actions().child(
                        button(
                            "refresh-connectors",
                            "Refresh",
                            Some(LucideIcon::RefreshCw),
                            (Tone::Quiet, Size::Regular),
                            !self.refreshing,
                            &look,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
                )
            })
            .into_any_element()
    }
}

impl Render for Skills {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let Some(list) = self.read.held() else {
            let page = cx.entity();
            return unlisted(
                &self.read,
                self.online,
                &self.machine_name,
                "skills",
                &look,
                std::rc::Rc::new(move |_, cx| page.update(cx, |this, cx| this.retry(cx))),
            );
        };
        let rows = engine_skill_rows(list, self.engine.as_ref());
        let cut = skills_cut_short(list);
        let shown = if rows.is_empty() {
            empty("No skills", LucideIcon::Sparkles, &look)
        } else {
            group(
                None,
                rows.into_iter().map(|skill| {
                    let harnesses = (!skill.harnesses.is_empty())
                        .then(|| end(&look).child(skill.harnesses.clone()));
                    cell(
                        gpui::SharedString::from(format!("skill-{}", skill.path)),
                        &look,
                    )
                    .child(cell_text(
                        skill.name.clone(),
                        (!skill.description.is_empty()).then(|| skill.description.clone().into()),
                        &look,
                    ))
                    .children(harnesses)
                }),
                &look,
            )
            .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_6()
            .children(notes(&self.read, self.online, &self.machine_name, &look))
            .children(cut.map(|text| note(text, &look)))
            .child(shown)
            .into_any_element()
    }
}

pub fn set_engine(settings: &Entity<Settings>, engine: Option<HarnessId>, cx: &mut App) {
    let pages = settings.read(cx).pages.clone();
    if let Some(page) = pages
        .get(&Page::Connectors)
        .and_then(|view| view.clone().downcast::<Connectors>().ok())
    {
        page.update(cx, |page, cx| {
            if page.engine != engine {
                page.engine = engine;
                cx.notify();
            }
        });
    }
    if let Some(page) = pages
        .get(&Page::Skills)
        .and_then(|view| view.clone().downcast::<Skills>().ok())
    {
        page.update(cx, |page, cx| {
            if page.engine != engine {
                page.engine = engine;
                cx.notify();
            }
        });
    }
}

pub fn open_connectors(
    machines: Entity<Machines>,
    machine: MachineId,
    machine_name: String,
    cx: &mut App,
) -> Entity<Connectors> {
    cx.new(|cx| Connectors::connected(machines, machine, machine_name, cx))
}

pub fn open_skills(
    machines: Entity<Machines>,
    machine: MachineId,
    machine_name: String,
    cx: &mut App,
) -> Entity<Skills> {
    cx.new(|cx| Skills::connected(machines, machine, machine_name, cx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_new_home_scope_drops_old_connector_rows_and_refresh_state(cx: &mut TestAppContext) {
        let connectors = cx.new(|_| {
            let mut page = Connectors::new("Atlas".into());
            page.cwd = Some("/old".into());
            page.read = Read::Ready(
                serde_json::from_value(serde_json::json!({"cwd":"/old","servers":[]}))
                    .expect("synthetic connectors"),
            );
            page.refreshing = true;
            page.refresh_error = Some("old scope error".into());
            page
        });
        let profile: MinibotProfile = serde_json::from_value(serde_json::json!({
            "name":"Mini", "shape":"squircle", "color":format!("#{:06X}", minicode_theme::FACE_COLORS[0]), "tone":"warm", "onboarded":true,"updatedAt":1,
            "home":{"sessionId":"home", "projectId":"p", "cwd":"/new"}
        })).expect("synthetic home");
        connectors.update(cx, |page, cx| page.home(profile, cx));
        connectors.read_with(cx, |page, _| {
            assert!(
                matches!(page.read, Read::Loading),
                "old scope rows must not be shown while the new cwd is loading"
            );
            assert!(!page.refreshing);
            assert!(page.refresh_error.is_none());
        });
    }
}
