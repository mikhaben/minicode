#[cfg(test)]
mod antigravity_tests;
mod data;
pub(crate) mod entries;
#[cfg(test)]
pub(crate) mod tests;
mod view;

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{App, Context, Entity, Subscription, Window};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::accounts::*;
use minicode_connection::minicode_protocol::sessions::HostSessionSummary;
use minicode_ui::popover::AnchorSlot;

use crate::machine::Machine;
pub use minicode_app_client::rules::terminal_tabs::RunningTerminal;

pub enum Action {
    Accounts(Machine),
    NewTerminal,
    ToggleTerminal(Option<String>),
}

pub type Dispatch = Rc<dyn Fn(Action, &mut Window, &mut App)>;

fn tone_ink(
    look: &minicode_theme::Theme,
    tone: minicode_app_client::rules::accounts::UsageTone,
) -> Option<gpui::Hsla> {
    (tone != minicode_app_client::rules::accounts::UsageTone::Normal)
        .then(|| minicode_ui::usage_meter::MeterLook::minicode(look).tone(tone.into()))
}

#[cfg(test)]
#[test]
fn a_window_at_ninety_percent_or_more_is_the_accounts_meters_red() {
    use minicode_app_client::rules::accounts::usage_tone;
    let look = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    let ink = |used| tone_ink(&look, usage_tone(used));
    assert_eq!(ink(100.), Some(look.failed));
    assert_eq!(ink(98.), Some(look.failed));
    assert_eq!(ink(75.), Some(look.needs));
    assert_eq!(ink(10.), None);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageTarget {
    pub session_id: String,
    pub harness: HarnessId,
    pub model: String,
}

impl UsageTarget {
    pub fn of(session: &HostSessionSummary) -> Self {
        Self {
            session_id: session.id.clone(),
            harness: session.harness,
            model: session.model.clone(),
        }
    }
}

pub struct UsageFooter {
    machine: Option<Machine>,
    session: Option<UsageTarget>,
    source: Option<UsageSource>,
    report: Option<UsageReport>,
    snapshot: Option<AccountsSnapshot>,
    labels: BTreeMap<String, String>,
    error: Option<String>,
    read_errors: BTreeMap<&'static str, String>,
    refreshing: bool,
    reset: Option<String>,
    open: bool,
    anchor: AnchorSlot,
    button: minicode_ui::focus::ButtonFocus,
    accounts: Option<Entity<minicode_connection::accounts::AccountsSession>>,
    accounts_changed: Option<Subscription>,
    signin: Option<Entity<crate::settings::accounts::AccountsPage>>,
    signin_changed: Option<Subscription>,
    auth_required: bool,
    seen_sign_ins: std::collections::HashSet<String>,
    session_view: Option<gpui::EntityId>,
    session_changed: Option<Subscription>,
    terminals: Vec<RunningTerminal>,
    terminal_open: bool,
    terminal_available: bool,
    terminal_active: bool,
    terminal_menu: bool,
    terminal_anchor: AnchorSlot,
    terminal_button: minicode_ui::focus::ButtonFocus,
    dispatch: Dispatch,
}

impl UsageFooter {
    pub fn new(dispatch: Dispatch, cx: &mut Context<Self>) -> Self {
        Self {
            machine: None,
            session: None,
            source: None,
            report: None,
            snapshot: None,
            labels: BTreeMap::new(),
            error: None,
            read_errors: BTreeMap::new(),
            refreshing: false,
            reset: None,
            open: false,
            anchor: AnchorSlot::default(),
            button: minicode_ui::focus::ButtonFocus::new(cx),
            accounts: None,
            accounts_changed: None,
            signin: None,
            signin_changed: None,
            auth_required: false,
            seen_sign_ins: std::collections::HashSet::new(),
            session_view: None,
            session_changed: None,
            terminals: Vec::new(),
            terminal_open: false,
            terminal_available: false,
            terminal_active: false,
            terminal_menu: false,
            terminal_anchor: AnchorSlot::default(),
            terminal_button: minicode_ui::focus::ButtonFocus::new(cx),
            dispatch,
        }
    }

    pub fn set_target(
        &mut self,
        machine: Option<Machine>,
        session: Option<UsageTarget>,
        cx: &mut Context<Self>,
    ) {
        let source = session
            .as_ref()
            .and_then(|session| usage_source(session.harness.as_str(), &session.model));
        let changed = self
            .machine
            .as_ref()
            .map(|machine| (&machine.id, machine.machines.entity_id()))
            != machine
                .as_ref()
                .map(|machine| (&machine.id, machine.machines.entity_id()))
            || self.source != source;
        if !changed {
            let drawn =
                |session: &Option<UsageTarget>| session.as_ref().map(|session| session.harness);
            let left = |session: &Option<UsageTarget>| {
                session.as_ref().map(|session| session.session_id.clone())
            };
            let switched = self.open && left(&self.session) != left(&session);
            if switched {
                self.open = false;
            }
            let redraw = switched || drawn(&self.session) != drawn(&session);
            self.session = session;
            if redraw {
                cx.notify();
            }
            return;
        }
        self.session = session;
        self.accounts = None;
        self.accounts_changed = None;
        self.signin_changed = None;
        self.signin = None;
        self.session_view = None;
        self.session_changed = None;
        self.auth_required = false;
        self.machine = machine;
        self.source = source;
        self.report = None;
        self.snapshot = None;
        self.labels.clear();
        self.reset = None;
        self.error = None;
        self.read_errors.clear();
        self.refreshing = false;
        self.open = false;
        self.mount_accounts(cx);
        cx.notify();
    }

    pub fn set_terminals(
        &mut self,
        terminals: Vec<RunningTerminal>,
        open: bool,
        active: bool,
        available: bool,
        cx: &mut Context<Self>,
    ) {
        if self.terminals == terminals
            && self.terminal_open == open
            && self.terminal_active == active
            && self.terminal_available == available
        {
            return;
        }
        self.terminals = terminals;
        self.terminal_open = open;
        self.terminal_active = active;
        self.terminal_available = available;
        cx.notify();
    }

    pub fn details_open(&self) -> bool {
        self.open
    }

    pub fn follow_session(
        &mut self,
        view: Option<Entity<crate::session_view::SessionView>>,
        cx: &mut Context<Self>,
    ) {
        if self.session_view == view.as_ref().map(Entity::entity_id) {
            return;
        }
        self.session_changed = None;
        self.session_view = view.as_ref().map(Entity::entity_id);
        self.open = false;
        self.auth_required = false;
        cx.notify();
        let Some(view) = view else {
            return;
        };
        let request = sign_in_request(view.read(cx));
        self.follow_sign_in(request);
        self.session_changed = Some(cx.observe(&view, move |footer, view, cx| {
            let request = sign_in_request(view.read(cx));
            if request.is_some() == footer.auth_required && !footer.newly_asked(&request) {
                return;
            }
            footer.follow_sign_in(request);
            cx.notify();
        }));
    }

    fn newly_asked(&self, request: &Option<String>) -> bool {
        request
            .as_ref()
            .is_some_and(|key| !self.seen_sign_ins.contains(key))
    }

    fn follow_sign_in(&mut self, request: Option<String>) {
        self.auth_required = request.is_some();
        if let Some(key) = request
            && self.seen_sign_ins.insert(key)
        {
            self.open = true;
        }
    }

    fn shows_usage(&self, now: i64) -> bool {
        use minicode_app_client::rules::accounts::{LoginUsage, is_stale_read, login_usage};
        self.open
            || self.needs_auth()
            || match login_usage(self.report.as_ref()) {
                LoginUsage::Blocked { .. } => true,
                LoginUsage::Windows { failed_read, .. } => {
                    !failed_read.is_some_and(|read| is_stale_read(&read, now))
                }
                LoginUsage::Reading | LoginUsage::Unavailable { .. } => false,
            }
    }

    fn needs_auth(&self) -> bool {
        matches!(
            self.source.as_ref().and_then(source_provider),
            Some(AccountProvider::Claude | AccountProvider::Codex | AccountProvider::Antigravity)
        ) && self
            .report
            .as_ref()
            .is_none_or(|report| report.windows.is_empty())
            && (self.auth_required
                || self
                    .report
                    .as_ref()
                    .and_then(|report| report.failure.as_ref())
                    .is_some_and(|failure| failure.reason == UsageFailureReason::NotSignedIn))
    }
}

fn sign_in_request(view: &crate::session_view::SessionView) -> Option<String> {
    use minicode_connection::minicode_protocol::sessions::Block;
    let session = &view.live().value()?.session;
    let typed = session
        .blocks
        .iter()
        .rev()
        .map(AsRef::as_ref)
        .take_while(|block| !matches!(block, Block::User(_)))
        .any(|block| matches!(block, Block::System(system) if system.auth_required));
    if ![
        HarnessId::new("claude"),
        HarnessId::new("codex"),
        HarnessId::new("antigravity"),
    ]
    .contains(&session.harness)
        || !typed
            && !minicode_app_client::rules::harness_login::latest_turn_needs_harness_login(
                &session.blocks,
            )
    {
        return None;
    }
    let anchor = session
        .blocks
        .iter()
        .rev()
        .find(|block| matches!(block.as_ref(), Block::User(_)))
        .or(session.blocks.last())
        .map_or("auth", |block| block.id());
    Some(format!("{}:{anchor}", session.id))
}

pub fn usage_source(harness: &str, model: &str) -> Option<UsageSource> {
    match harness {
        "claude" => Some(UsageSource::Place {
            provider: AccountProvider::Claude,
            place_id: "default".into(),
        }),
        "codex" => Some(UsageSource::Place {
            provider: AccountProvider::Codex,
            place_id: "default".into(),
        }),
        "opencode" => Some(UsageSource::OpencodeGo),
        "antigravity" => Some(UsageSource::Place {
            provider: AccountProvider::Antigravity,
            place_id: "default".into(),
        }),
        "pi" => {
            let (provider, model) = model.strip_prefix("pi:")?.trim().split_once('/')?;
            if model.is_empty() {
                return None;
            }
            Some(UsageSource::Pi {
                provider: match provider {
                    "anthropic" => PiUsageProvider::Anthropic,
                    "openai-codex" => PiUsageProvider::OpenaiCodex,
                    _ => return None,
                },
            })
        }
        _ => None,
    }
}

use minicode_connection::accounts::source_provider;
