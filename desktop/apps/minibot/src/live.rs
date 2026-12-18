use std::collections::{HashMap, HashSet};
use std::time::Duration;

mod actions;
mod commands;
#[path = "settings_connection.rs"]
mod settings_connection;

use commands::{follow, profile_event, read_failure_reason, run, session_event, settings_event};

use gpui::{App, AppContext, Context, Entity, EventEmitter, Subscription, Task};
use minibot_native::machine_services;
use minibot_native::this_app::{ThisApp, peer_identity, release};
use minicode_app_client::rules::attachments::MAX_ATTACHMENT_BYTES;
use minicode_app_client::rules::blobs::read_blob;
use minicode_app_client::rules::follow_up::{FollowUpMethod, follow_up_method};
use minicode_app_client::rules::machine_status::{
    ConnectionGrace, ConnectionState, LinkState, shown_daemon_state,
};
use minicode_app_client::rules::requests::{TurnRequest, active_run, open_request};
use minicode_connection::link::{CommandError, LinkSubscription, MachineStatus};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::{ClientOptions, Step};
use minicode_connection::minicode_protocol::auth::DeviceIdentity;
use minicode_connection::minicode_protocol::blobs::BlobsRead;
#[cfg(test)]
use minicode_connection::minicode_protocol::blobs::{BlobUploadParams, BlobsUpload};
use minicode_connection::minicode_protocol::minibot::{
    MINIBOT_APP, MinibotProfile, MinibotProfileTopic, MinibotProfileTopicParams,
};
use minicode_connection::minicode_protocol::sessions::{
    ApprovalDecision, Attachment, HostSession, QuestionReply, RequestId, SessionAnswerParams,
    SessionApproveParams, SessionCancelParams, SessionMarkSeenParams, SessionQueueParams,
    SessionQueueRemoveParams, SessionQueueResumeParams, SessionSendParams, SessionSteerParams,
    SessionSync, SessionTopic, SessionTopicParams, SessionUpdateParams,
    SessionUsageLimitUpdateParams, SessionsAnswer, SessionsApprove, SessionsCancel,
    SessionsMarkSeen, SessionsQueue, SessionsQueueRemove, SessionsQueueResume, SessionsSend,
    SessionsSteer, SessionsUpdate, SessionsUsageLimitUpdate,
};
use minicode_connection::minicode_protocol::settings::{
    FollowUpBehavior, SettingsTopic, SettingsTopicParams,
};
use minicode_connection::minicode_protocol::{ClientKind, Topic};
use minicode_launch::MockEndpoint;
use minicode_minibot_logic::rules::queue::queue_paused;
use minicode_ui::clock::ExecutorClock;
use minicode_ui::photos::{Decoded, ImageLoad, decoded_image};
use tokio::runtime::Handle;

use minicode_app_client::rules::session_sync::{Synced, apply_session_sync_to};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Unconfigured,
    Connecting,
    Open {
        generation: u32,
        environment: String,
    },
    Reconnecting {
        attempt: u32,
        message: String,
    },
    Failed {
        reason: String,
        message: String,
    },
}

impl Status {
    pub fn link(&self) -> Option<LinkState> {
        Some(match self {
            Status::Unconfigured => return None,
            Status::Connecting => LinkState::Connecting,
            Status::Open { .. } => LinkState::Open,
            Status::Reconnecting { attempt, message } => LinkState::Reconnecting {
                attempt: *attempt,
                message: message.clone(),
            },
            Status::Failed { reason, message } => LinkState::Failed {
                reason: reason.clone(),
                message: message.clone(),
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestMethod {
    Approve,
    Answer,
    QueueRemove,
    QueueResume,
    UsageLimit,
    Archive,
    Cancel,
}

pub const USAGE_LIMIT: &str = "usage-limit";
pub const ARCHIVE: &str = "archive";
pub const STOP: &str = "stop";
pub const SESSION_WORKING: &str = "session_working";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitChange {
    ResumeAtReset(bool),
    Dismiss,
}

const QUEUE_PREFIX: &str = "queue:";
pub const QUEUE_RESUME: &str = "queue:resume";

pub fn queue_key(queue_id: &str) -> String {
    format!("{QUEUE_PREFIX}{queue_id}")
}

fn queue_keys(home: Option<&HostSession>) -> HashSet<String> {
    let Some(home) = home else {
        return HashSet::new();
    };
    let session = &home.session;
    session
        .queued_messages
        .iter()
        .map(|message| queue_key(&message.id))
        .chain(queue_paused(session).then(|| QUEUE_RESUME.to_owned()))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    Pending,
    Accepted,
    Uncertain {
        command_id: String,
        method: RequestMethod,
    },
    Refused(String),
    Gone,
}

impl RequestOutcome {
    pub fn holds(&self) -> bool {
        matches!(
            self,
            RequestOutcome::Pending | RequestOutcome::Accepted | RequestOutcome::Uncertain { .. }
        )
    }
}

const GONE_REASONS: &[&str] = &["already_resolved", "stale_run"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pending,
    Uncertain {
        command_id: String,
        method: FollowUpMethod,
    },
    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FollowUp {
    Reading,
    Known(FollowUpBehavior),
    Unavailable(String),
}

const FOLLOW_UP_UNAVAILABLE: &str = "Machine follow-up setting is unavailable";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sending {
    pub send_id: String,
    pub text: String,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub send_id: String,
}

impl EventEmitter<Accepted> for Live {}

pub(crate) enum Sink {
    Machines {
        machines: Entity<Machines>,
        id: MachineId,
    },
    #[cfg(test)]
    Recorded(futures::channel::mpsc::UnboundedSender<Command>),
}

struct WaitingSend {
    environment: String,
    session_id: String,
    seen: Option<(
        Option<String>,
        minicode_connection::minicode_protocol::sessions::SessionStatus,
    )>,
    attachments: Vec<Attachment>,
}

pub struct Live {
    pub(crate) agent: Option<Entity<crate::session_agent::SessionAgent>>,
    pub status: Status,
    environment: Option<String>,
    pub profile: Option<MinibotProfile>,
    pub home: Option<HostSession>,
    first_refusal: Option<String>,
    pub sending: Option<Sending>,
    waiting_send: Option<WaitingSend>,
    checking: bool,
    pub retrying: Option<Sending>,
    pub seen_at: Option<i64>,
    pub failure: Option<String>,
    pub ended: Option<String>,
    pub follow_up: FollowUp,
    pub requests: HashMap<String, RequestOutcome>,
    pub images: HashMap<String, ImageLoad>,
    pub resyncing: bool,
    sink: Option<Sink>,
    following: Option<String>,
    forced: Option<LinkState>,
    grace: Option<ConnectionGrace>,
    clock: ExecutorClock,
    feed: Option<Task<()>>,
    deadline: Option<Task<()>>,
    _profile: Option<Task<()>>,
    _settings: Option<Task<()>>,
    _status: Option<Subscription>,
}

#[derive(Debug)]
pub(crate) enum Command {
    Send {
        send_id: String,
        method: FollowUpMethod,
        session_id: String,
        text: String,
        attachments: Vec<Attachment>,
    },
    Retry {
        send_id: String,
        method: FollowUpMethod,
        command_id: String,
    },
    Cancel {
        session_id: String,
        run_id: Option<String>,
    },
    Approve {
        session_id: String,
        run_id: String,
        request_id: String,
        decision: ApprovalDecision,
    },
    Answer {
        session_id: String,
        run_id: String,
        request_id: String,
        reply: QuestionReply,
    },
    RetryRequest {
        request_id: String,
        method: RequestMethod,
        command_id: String,
    },
    MarkSeen {
        project_id: String,
        session_id: String,
    },
    QueueRemove {
        session_id: String,
        queue_id: String,
    },
    QueueResume {
        session_id: String,
    },
    UsageLimit {
        session_id: String,
        change: LimitChange,
    },
    Archive {
        project_id: String,
        session_id: String,
        stop_working: bool,
    },
    ReadBlob {
        blob_id: String,
        size: u64,
    },
    Reconnect,
}

#[derive(Debug)]
enum Event {
    Status(Status),
    Profile(Box<MinibotProfile>),
    Session(Box<SessionSync>),
    SessionEnded(String),
    FeedEnded(String),
    FollowUp(FollowUp),
    Command(CommandOutcome),
    Request {
        request_id: String,
        outcome: RequestOutcome,
    },
    Seen(i64),
    Image {
        blob_id: String,
        result: Result<Decoded, String>,
    },
}

#[derive(Debug)]
enum CommandOutcome {
    Sent {
        send_id: String,
    },
    Uncertain {
        send_id: String,
        command_id: String,
        method: FollowUpMethod,
    },
    Failed {
        send_id: Option<String>,
        message: String,
    },
}

impl CommandOutcome {
    fn send_id(&self) -> Option<&str> {
        match self {
            CommandOutcome::Sent { send_id } | CommandOutcome::Uncertain { send_id, .. } => {
                Some(send_id)
            }
            CommandOutcome::Failed { send_id, .. } => send_id.as_deref(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Settled {
    Accepted(String),
    Failure(String),
    Kept,
}

fn settle(sending: &mut Option<Sending>, outcome: CommandOutcome) -> Settled {
    let current = |sending: &mut Option<Sending>, send_id: &str| {
        sending
            .as_mut()
            .filter(|sending| sending.send_id == send_id)
            .is_some()
    };
    match outcome {
        CommandOutcome::Sent { send_id } => {
            if current(sending, &send_id) {
                *sending = None;
                Settled::Accepted(send_id)
            } else {
                Settled::Kept
            }
        }
        CommandOutcome::Uncertain {
            send_id,
            command_id,
            method,
        } => match sending
            .as_mut()
            .filter(|sending| sending.send_id == send_id)
        {
            Some(sending) => {
                sending.outcome = Outcome::Uncertain { command_id, method };
                Settled::Kept
            }
            None => Settled::Failure(format!(
                "A message may not have been sent (command {command_id})"
            )),
        },
        CommandOutcome::Failed { send_id, message } => match sending
            .as_mut()
            .filter(|sending| Some(&sending.send_id) == send_id.as_ref())
        {
            Some(sending) => {
                sending.outcome = Outcome::Refused(message);
                Settled::Kept
            }
            None => Settled::Failure(message),
        },
    }
}

pub(crate) fn options(device: Option<DeviceIdentity>) -> ClientOptions {
    let release = release();
    ClientOptions {
        device,
        version: release.version,
        stamp: release.stamp,
        id: "minibot-native".into(),
        kind: ClientKind::Desktop,
        name: "Mini".into(),
        app: Some(MINIBOT_APP),
        grant: None,
        features: Vec::new(),
        observer: None,
    }
}

fn machine_status(status: &MachineStatus) -> Status {
    match status {
        MachineStatus::Connecting => Status::Connecting,
        MachineStatus::Open { welcome } => Status::Open {
            generation: welcome.protocol,
            environment: welcome.environment_id.clone(),
        },
        MachineStatus::Reconnecting {
            attempt, message, ..
        } => Status::Reconnecting {
            attempt: *attempt,
            message: message.clone(),
        },
        MachineStatus::Failed { reason, message } => Status::Failed {
            reason: reason.clone(),
            message: message.clone(),
        },
    }
}

impl Live {
    pub fn new(endpoint: Option<MockEndpoint>, runtime: &Handle, cx: &mut Context<Live>) -> Live {
        let Some(endpoint) = endpoint else {
            return Live::with_sink(Status::Unconfigured, None, cx);
        };
        let id = MachineId::local();
        let machines = cx.new(|cx| {
            let mut machines = Machines::new(runtime.clone(), options(None));
            machines.connect_url(id.clone(), endpoint.url, endpoint.ticket, cx);
            machines
        });
        Live::on_machine(machines, id, cx)
    }

    pub fn local(data_root: &std::path::Path, runtime: &Handle, cx: &mut Context<Live>) -> Live {
        let (local, peers) = match machine_services::real_ports(data_root, runtime) {
            Ok(ports) => ports,
            Err(message) => {
                let mut live = Live::with_sink(Status::Unconfigured, None, cx);
                live.failure = Some(message);
                return live;
            }
        };
        let this_app = ThisApp::load(data_root);
        let device = this_app.identity().clone();
        let machines = cx.new(|_| Machines::new(runtime.clone(), options(Some(device))));
        let identity = peer_identity(this_app.identity());
        cx.set_global(this_app);
        machine_services::start(&machines, local, peers, identity, runtime.clone(), cx);
        Live::on_machine(machines, MachineId::local(), cx)
    }

    pub fn on_machine(machines: Entity<Machines>, id: MachineId, cx: &mut Context<Live>) -> Live {
        let status = machines
            .read(cx)
            .status(&id)
            .map_or(Status::Connecting, machine_status);
        let watched = id.clone();
        let observed = cx.observe(&machines, move |live, machines, cx| {
            if let Some(status) = machines.read(cx).status(&watched).map(machine_status)
                && status != live.status
            {
                live.apply(Event::Status(status), cx);
            }
            live.set_checking(machines.read(cx).checking(&watched), cx);
        });
        let profile = machines
            .read(cx)
            .subscribe::<MinibotProfileTopic>(&id, MinibotProfileTopicParams::default());
        let settings = machines
            .read(cx)
            .subscribe::<SettingsTopic>(&id, SettingsTopicParams {});
        let mut live = Live::with_sink(status, Some(Sink::Machines { machines, id }), cx);
        live._status = Some(observed);
        match profile {
            Ok(subscription) => live._profile = Some(follow(subscription, profile_event, cx)),
            Err(error) => live.failure = Some(format!("minibot.profile: {error}")),
        }
        live.follow_up = match settings {
            Ok(subscription) => {
                live._settings = Some(follow(subscription, settings_event, cx));
                FollowUp::Reading
            }
            Err(error) => FollowUp::Unavailable(format!("Follow-up setting unavailable ({error})")),
        };
        live.feed_grace(cx);
        live
    }

    pub fn following(
        machines: Entity<Machines>,
        id: MachineId,
        session_id: String,
        cx: &mut Context<Live>,
    ) -> Live {
        let mut live = Live::on_machine(machines, id, cx);
        live.following = Some(session_id);
        live.follow_home(cx);
        live
    }

    pub fn machine(&self) -> Option<(Entity<Machines>, MachineId)> {
        match &self.sink {
            Some(Sink::Machines { machines, id }) => Some((machines.clone(), id.clone())),
            _ => None,
        }
    }

    pub(crate) fn with_sink(status: Status, sink: Option<Sink>, cx: &mut Context<Live>) -> Live {
        let environment = match &status {
            Status::Open { environment, .. } => Some(environment.clone()),
            _ => None,
        };
        Live {
            agent: None,
            status,
            environment,
            profile: None,
            home: None,
            first_refusal: None,
            sending: None,
            waiting_send: None,
            checking: false,
            retrying: None,
            seen_at: None,
            failure: None,
            ended: None,
            follow_up: FollowUp::Reading,
            requests: HashMap::new(),
            images: HashMap::new(),
            resyncing: false,
            sink,
            following: None,
            forced: None,
            grace: None,
            clock: ExecutorClock::start(cx),
            feed: None,
            deadline: None,
            _profile: None,
            _settings: None,
            _status: None,
        }
    }

    fn apply(&mut self, event: Event, cx: &mut Context<Live>) {
        match event {
            Event::Status(status) => {
                if let Status::Open { environment, .. } = &status {
                    self.environment = Some(environment.clone());
                }
                if matches!(status, Status::Connecting | Status::Reconnecting { .. }) {
                    self.resyncing = true;
                }
                self.status = status;
                self.feed_grace(cx);
            }
            Event::Profile(profile) => {
                let home = profile.home.as_ref().map(|home| home.session_id.clone());
                if self.profile.is_none()
                    && let Status::Open { generation, .. } = &self.status
                {
                    eprintln!(
                        "connected generation={generation} home={}",
                        home.as_deref().unwrap_or("none")
                    );
                }
                let moved = self.following.is_none() && home.as_deref() != self.home_id();
                self.profile = Some(*profile);
                if moved {
                    self.home = None;
                    self.follow_home(cx);
                }
            }
            Event::Session(sync) => match apply_session_sync_to(&mut self.home, *sync) {
                Synced::Applied => {
                    self.resyncing = false;
                    self.ended = None;
                    let shown = queue_keys(self.home.as_ref());
                    self.requests
                        .retain(|key, _| !key.starts_with(QUEUE_PREFIX) || shown.contains(key));
                }
                Synced::Resubscribe => {
                    self.resyncing = true;
                    self.follow_home(cx);
                }
            },
            Event::FollowUp(follow_up) => self.follow_up = follow_up,
            Event::Request {
                request_id,
                outcome,
            } => {
                if !request_id.starts_with(QUEUE_PREFIX)
                    || queue_keys(self.home.as_ref()).contains(&request_id)
                {
                    self.requests.insert(request_id, outcome);
                }
            }
            Event::SessionEnded(reason) => {
                self.refuse_waiting_send(&reason);
                self.failure = Some(format!("The conversation ended: {reason}"))
            }
            Event::FeedEnded(reason) => self.ended = Some(reason),
            Event::Seen(at) => self.seen_at = Some(self.seen_at.map_or(at, |seen| seen.max(at))),
            Event::Image { blob_id, result } => {
                let load = match result {
                    Ok(image) => ImageLoad::Ready(image),
                    Err(error) => ImageLoad::Failed(error),
                };
                self.images.insert(blob_id, load);
            }
            Event::Command(outcome)
                if outcome.send_id().is_some()
                    && self.retrying.as_ref().map(|retry| retry.send_id.as_str())
                        == outcome.send_id() =>
            {
                if let Settled::Failure(message) = settle(&mut self.retrying, outcome) {
                    self.failure = Some(message);
                }
                if let Some(Sending {
                    outcome: Outcome::Refused(message),
                    ..
                }) = &self.retrying
                {
                    self.failure = Some(message.clone());
                    self.retrying = None;
                }
            }
            Event::Command(outcome) => match settle(&mut self.sending, outcome) {
                Settled::Accepted(send_id) => cx.emit(Accepted { send_id }),
                Settled::Failure(message) => self.failure = Some(message),
                Settled::Kept => {}
            },
        }
        self.flush_waiting_send(cx);
        cx.notify();
    }

    pub fn now_ms(&self, cx: &App) -> i64 {
        self.clock.now_ms(cx)
    }

    pub fn force(&mut self, link: Option<LinkState>, cx: &mut Context<Live>) {
        self.forced = link;
        self.feed_grace(cx);
        cx.notify();
    }

    pub fn link(&self) -> Option<LinkState> {
        self.forced.clone().or_else(|| self.status.link())
    }

    pub fn forced(&self) -> bool {
        self.forced.is_some()
    }

    pub fn connection_state(&self) -> Option<ConnectionState> {
        self.grace
            .as_ref()
            .map(|grace| shown_daemon_state(grace.connection()))
    }

    pub(crate) fn set_checking(&mut self, checking: bool, cx: &mut Context<Live>) {
        if checking != self.checking {
            self.checking = checking;
            self.feed_grace(cx);
            self.flush_waiting_send(cx);
            cx.notify();
        }
    }

    fn feed_grace(&mut self, cx: &mut Context<Live>) {
        let Some(link) = self.link() else {
            self.grace = None;
            self.deadline = None;
            return;
        };
        let now = self.now_ms(cx);
        match &mut self.grace {
            Some(grace) if grace.connection().status != link => grace.update(link, None, now),
            Some(_) => {}
            None => {
                let mut grace = ConnectionGrace::new(link, true);
                grace.start(now);
                self.grace = Some(grace);
            }
        }
        if let Some(grace) = &mut self.grace {
            grace.set_probing(self.checking, now);
        }
        self.arm_deadline(cx);
    }

    fn arm_deadline(&mut self, cx: &mut Context<Live>) {
        let Some(deadline) = self
            .grace
            .as_ref()
            .and_then(ConnectionGrace::next_deadline_ms)
        else {
            self.deadline = None;
            return;
        };
        let wait = Duration::from_millis((deadline - self.now_ms(cx)).max(0) as u64);
        self.deadline = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _closed = this.update(cx, |live, cx| {
                let now = live.now_ms(cx);
                if let Some(grace) = &mut live.grace
                    && grace.advance(now, false)
                {
                    cx.notify();
                }
                live.arm_deadline(cx);
            });
        }));
    }

    fn follow_home(&mut self, cx: &mut Context<Live>) {
        self.feed = None;
        let Some(Sink::Machines { machines, id }) = &self.sink else {
            return;
        };
        let Some(session_id) = self.home_id().map(str::to_owned) else {
            return;
        };
        let params = SessionTopicParams {
            session_id,
            view: Default::default(),
            app: None,
            window: None,
        };
        match machines.read(cx).subscribe::<SessionTopic>(id, params) {
            Ok(subscription) => self.feed = Some(follow(subscription, session_event, cx)),
            Err(error) => self.ended = Some(read_failure_reason(&error)),
        }
    }

    fn command(&self, command: Command, cx: &mut Context<Live>) {
        match &self.sink {
            Some(Sink::Machines { machines, id }) => run(machines, id, command, cx),
            #[cfg(test)]
            Some(Sink::Recorded(sender)) => {
                let _closed = sender.unbounded_send(command);
            }
            None => {}
        }
    }

    #[cfg(test)]
    pub(crate) fn simulate_session(&mut self, sync: SessionSync, cx: &mut Context<Live>) {
        self.apply(Event::Session(Box::new(sync)), cx);
    }

    #[cfg(test)]
    pub(crate) fn simulate_profile(&mut self, profile: MinibotProfile, cx: &mut Context<Live>) {
        self.apply(Event::Profile(Box::new(profile)), cx);
    }

    #[cfg(test)]
    pub(crate) fn simulate_image(
        &mut self,
        blob_id: String,
        image: Decoded,
        cx: &mut Context<Live>,
    ) {
        self.apply(
            Event::Image {
                blob_id,
                result: Ok(image),
            },
            cx,
        );
    }

    #[cfg(test)]
    pub fn open_at(&mut self, environment: &str) {
        self.environment = Some(environment.to_owned());
        self.status = Status::Open {
            generation: 1,
            environment: environment.to_owned(),
        };
    }

    pub fn environment(&self) -> Option<&str> {
        self.environment.as_deref()
    }

    pub fn follows(&self) -> Option<&str> {
        self.following.as_deref()
    }

    pub fn home_id(&self) -> Option<&str> {
        if let Some(following) = &self.following {
            return Some(following);
        }
        self.profile
            .as_ref()?
            .home
            .as_ref()
            .map(|home| home.session_id.as_str())
    }
}

#[cfg(test)]
pub(crate) mod tests;
