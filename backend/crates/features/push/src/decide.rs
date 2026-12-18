use minicode_protocol::notifications::{Notification, NotificationKind};
use minicode_protocol::push::PushAlerts;
use minicode_protocol::settings::NotificationCategory;
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::ClientInfo;

pub(crate) const DESKTOP_ACTIVE_MS: i64 = 120_000;

const TITLE_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushEvent {
    pub row: Notification,
    pub app: AppId,
    pub failed: bool,
    pub background_running: bool,
    pub alert_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Phone {
    pub device_id: String,
    pub app: AppId,
    pub alerts: PushAlerts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlertClass {
    Attention,
    Finished,
    Automations,
}

impl AlertClass {
    pub(crate) fn wanted(self, alerts: PushAlerts) -> bool {
        match self {
            AlertClass::Attention => alerts.attention,
            AlertClass::Finished => alerts.finished,
            AlertClass::Automations => alerts.automations,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Opens {
    Session(String),
    Automation(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Alert {
    pub device_id: String,
    pub app: AppId,
    pub title: String,
    pub body: String,
    pub status: &'static str,
    pub opens: Opens,
    pub class: AlertClass,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    Drop,
    WaitUntil(i64),
    Send(Vec<Alert>),
}

pub(crate) fn decide(
    event: &PushEvent,
    inserted_at: i64,
    machine_on: bool,
    phones: &[Phone],
    clients: &[ClientInfo],
    waited: bool,
) -> Decision {
    let (Some(body), Some(class), Some(opens)) = (body(event), class(event), opens(event)) else {
        return Decision::Drop;
    };
    let phones: Vec<&Phone> = phones
        .iter()
        .filter(|phone| phone.app == event.app && class.wanted(phone.alerts))
        .collect();
    if !machine_on || phones.is_empty() {
        return Decision::Drop;
    }
    let focused_at = clients
        .iter()
        .filter(|client| {
            matches!(client.kind, ClientKind::Desktop | ClientKind::Web)
                && client.app == Some(event.app)
        })
        .filter_map(|client| client.focused_at)
        .max();
    if let Some(focused_at) = focused_at {
        if focused_at > inserted_at {
            return Decision::Drop;
        }
        if !waited && inserted_at - focused_at < DESKTOP_ACTIVE_MS {
            return Decision::WaitUntil(focused_at + DESKTOP_ACTIVE_MS);
        }
    }
    let title: String = event.row.title.chars().take(TITLE_CHARS).collect();
    Decision::Send(
        phones
            .into_iter()
            .map(|phone| Alert {
                device_id: phone.device_id.clone(),
                app: phone.app,
                title: title.clone(),
                body: body.clone(),
                status: status(event),
                opens: opens.clone(),
                class,
            })
            .collect(),
    )
}

fn opens(event: &PushEvent) -> Option<Opens> {
    match &event.row.session_id {
        Some(session_id) => Some(Opens::Session(session_id.clone())),
        None if event.row.category == Some(NotificationCategory::AutomationFinished) => {
            minicode_protocol::automations::paused_alert_automation(&event.row.id)
                .map(|automation_id| Opens::Automation(automation_id.to_owned()))
        }
        None => None,
    }
}

fn class(event: &PushEvent) -> Option<AlertClass> {
    match event.row.kind {
        NotificationKind::Approval | NotificationKind::Question => Some(AlertClass::Attention),
        NotificationKind::Finished
            if event.row.category == Some(NotificationCategory::AutomationFinished) =>
        {
            Some(AlertClass::Automations)
        }
        NotificationKind::Finished => Some(AlertClass::Finished),
        NotificationKind::Reminder
        | NotificationKind::Inbox
        | NotificationKind::Account
        | NotificationKind::Unknown => None,
    }
}

fn status(event: &PushEvent) -> &'static str {
    match event.row.kind {
        NotificationKind::Approval | NotificationKind::Question => "needs",
        _ if event.failed => "failed",
        _ => "finished",
    }
}

fn body(event: &PushEvent) -> Option<String> {
    if let Some(text) = &event.alert_text {
        return Some(text.clone());
    }
    let word = match event.row.kind {
        NotificationKind::Finished if event.failed => Some("Failed"),
        NotificationKind::Finished if event.background_running => {
            Some("Finished, background task still running")
        }
        NotificationKind::Finished => Some("Finished"),
        NotificationKind::Approval => Some("Needs your approval"),
        NotificationKind::Question => Some("Has a question"),
        NotificationKind::Reminder
        | NotificationKind::Inbox
        | NotificationKind::Account
        | NotificationKind::Unknown => None,
    };
    word.map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use minicode_kernel::ClientId;
    use minicode_runtime::Via;

    use super::*;

    const MINIBOT: AppId = AppId::new("minibot");
    const INSERTED: i64 = 1_000_000;

    fn event(kind: NotificationKind) -> PushEvent {
        PushEvent {
            row: Notification {
                id: "row".to_owned(),
                kind,
                session_id: Some("session".to_owned()),
                project_id: None,
                category: None,
                title: "Fix the login".to_owned(),
                body: Some("the agent's reply".to_owned()),
                created_at: INSERTED,
                acknowledged_at: None,
                opened_at: None,
                open_consumed_at: None,
            },
            app: AppId::MINICODE,
            failed: false,
            background_running: false,
            alert_text: None,
        }
    }

    fn phone() -> Phone {
        Phone {
            device_id: "phone".to_owned(),
            app: AppId::MINICODE,
            alerts: PushAlerts::default(),
        }
    }

    fn client(kind: ClientKind, app: AppId, focused_at: Option<i64>) -> ClientInfo {
        ClientInfo {
            id: ClientId("client".to_owned()),
            kind,
            name: "client".to_owned(),
            app: Some(app),
            features: Vec::new(),
            connected_at: 1,
            focused_at,
            window: None,
            via: Via::Socket,
            device: None,
        }
    }

    fn alert(body: &'static str) -> Decision {
        Decision::Send(vec![Alert {
            device_id: "phone".to_owned(),
            app: AppId::MINICODE,
            title: "Fix the login".to_owned(),
            body: body.to_owned(),
            status: match body {
                "Needs your approval" | "Has a question" => "needs",
                "Failed" => "failed",
                _ => "finished",
            },
            opens: Opens::Session("session".to_owned()),
            class: match body {
                "Needs your approval" | "Has a question" => AlertClass::Attention,
                _ => AlertClass::Finished,
            },
        }])
    }

    fn away(event: &PushEvent, clients: &[ClientInfo], waited: bool) -> Decision {
        decide(event, INSERTED, true, &[phone()], clients, waited)
    }

    #[test]
    fn each_phone_hears_only_what_its_toggles_ask_for() {
        let with = |alerts: PushAlerts| Phone { alerts, ..phone() };
        let sends = |event: &PushEvent, phone: Phone| {
            matches!(
                decide(event, INSERTED, true, &[phone], &[], false),
                Decision::Send(_)
            )
        };
        let finished = event(NotificationKind::Finished);
        let mut automation = event(NotificationKind::Finished);
        automation.row.category = Some(NotificationCategory::AutomationFinished);
        let approval = event(NotificationKind::Approval);
        let question = event(NotificationKind::Question);
        let only_attention = PushAlerts {
            attention: true,
            finished: false,
            automations: false,
        };
        let only_finished = PushAlerts {
            attention: false,
            finished: true,
            automations: false,
        };
        let only_automations = PushAlerts {
            attention: false,
            finished: false,
            automations: true,
        };
        assert!(sends(&approval, with(only_attention)));
        assert!(sends(&question, with(only_attention)));
        assert!(!sends(&finished, with(only_attention)));
        assert!(!sends(&automation, with(only_attention)));
        assert!(sends(&finished, with(only_finished)));
        assert!(!sends(&automation, with(only_finished)));
        assert!(!sends(&approval, with(only_finished)));
        assert!(sends(&automation, with(only_automations)));
        assert!(!sends(&finished, with(only_automations)));
    }

    #[test]
    fn a_turn_announced_over_running_work_says_so() {
        let mut finished = event(NotificationKind::Finished);
        finished.background_running = true;
        assert_eq!(
            away(&finished, &[], false),
            alert("Finished, background task still running")
        );
    }

    #[test]
    fn only_session_rows_alert_each_with_its_status_word() {
        let cases = [
            (NotificationKind::Finished, false, Some("Finished")),
            (NotificationKind::Finished, true, Some("Failed")),
            (
                NotificationKind::Approval,
                false,
                Some("Needs your approval"),
            ),
            (NotificationKind::Question, false, Some("Has a question")),
            (NotificationKind::Reminder, false, None),
            (NotificationKind::Inbox, false, None),
            (NotificationKind::Account, false, None),
            (NotificationKind::Unknown, false, None),
        ];
        for (kind, failed, word) in cases {
            let row = PushEvent {
                failed,
                ..event(kind)
            };
            let expected = word.map_or(Decision::Drop, alert);
            assert_eq!(away(&row, &[], false), expected, "{kind:?} failed={failed}");
        }
    }

    #[test]
    fn n4_an_automation_alert_says_what_happened_in_its_own_words() {
        let mut row = event(NotificationKind::Finished);
        row.row.category = Some(NotificationCategory::AutomationFinished);
        row.row.title = "Morning brief".to_owned();
        row.failed = true;
        row.alert_text = Some("Paused after 3 failed runs".to_owned());
        let Decision::Send(alerts) = away(&row, &[], false) else {
            panic!("an automation alert sends");
        };
        assert_eq!(alerts[0].title, "Morning brief");
        assert_eq!(alerts[0].body, "Paused after 3 failed runs");
        assert_eq!(alerts[0].class, AlertClass::Automations);
    }

    #[test]
    fn a_row_without_a_session_does_not_alert() {
        let mut row = event(NotificationKind::Finished);
        row.row.session_id = None;
        assert_eq!(away(&row, &[], false), Decision::Drop);
        row.row.category = Some(NotificationCategory::AutomationFinished);
        row.row.id = "automation-failed:run-1".to_owned();
        assert_eq!(
            away(&row, &[], false),
            Decision::Drop,
            "an automation alert that names no automation still opens nothing"
        );
    }

    #[test]
    fn n2_a_pause_without_a_session_alerts_and_opens_its_automation() {
        let mut row = event(NotificationKind::Finished);
        row.row.session_id = None;
        row.row.category = Some(NotificationCategory::AutomationFinished);
        row.row.id = minicode_protocol::automations::paused_alert_id("daily:brief", 7);
        row.alert_text = Some("Paused when its session was deleted".to_owned());
        let Decision::Send(alerts) = away(&row, &[], false) else {
            panic!("the pause alerts");
        };
        assert_eq!(alerts[0].opens, Opens::Automation("daily:brief".to_owned()));
        assert_eq!(alerts[0].body, "Paused when its session was deleted");
        assert_eq!(alerts[0].class, AlertClass::Automations);
    }

    #[test]
    fn a_present_desktop_delays_the_alert_once() {
        let row = event(NotificationKind::Finished);
        let focus = INSERTED - 60_000;
        let clients = [client(ClientKind::Desktop, AppId::MINICODE, Some(focus))];
        assert_eq!(
            away(&row, &clients, false),
            Decision::WaitUntil(INSERTED + 60_000)
        );
        assert_eq!(away(&row, &clients, true), alert("Finished"));
    }

    #[test]
    fn a_focus_after_the_insert_drops_the_alert() {
        let row = event(NotificationKind::Finished);
        for kind in [ClientKind::Desktop, ClientKind::Web] {
            let clients = [client(kind, AppId::MINICODE, Some(INSERTED + 1))];
            assert_eq!(away(&row, &clients, false), Decision::Drop, "{kind:?}");
            assert_eq!(away(&row, &clients, true), Decision::Drop, "{kind:?}");
        }
    }

    #[test]
    fn a_focus_turns_stale_after_two_minutes() {
        let row = event(NotificationKind::Finished);
        let at = |focus| [client(ClientKind::Desktop, AppId::MINICODE, Some(focus))];
        assert_eq!(
            away(&row, &at(INSERTED - 120_000), false),
            alert("Finished")
        );
        assert_eq!(
            away(&row, &at(INSERTED - 119_999), false),
            Decision::WaitUntil(INSERTED + 1)
        );
    }

    #[test]
    fn only_a_focused_desktop_of_the_app_counts_as_present() {
        let row = event(NotificationKind::Finished);
        let recent = Some(INSERTED - 1_000);
        for clients in [
            client(ClientKind::Mobile, AppId::MINICODE, recent),
            client(ClientKind::Desktop, MINIBOT, recent),
            client(ClientKind::Desktop, AppId::MINICODE, None),
            client(ClientKind::Cli, AppId::MINICODE, recent),
        ] {
            let kind = clients.kind;
            assert_eq!(away(&row, &[clients], false), alert("Finished"), "{kind:?}");
        }
    }

    #[test]
    fn the_switch_and_the_app_choose_the_phones() {
        let row = event(NotificationKind::Finished);
        let other = Phone {
            device_id: "bot-phone".to_owned(),
            app: MINIBOT,
            alerts: PushAlerts::default(),
        };
        let both = [phone(), other.clone()];
        assert_eq!(
            decide(&row, INSERTED, true, &both, &[], false),
            alert("Finished")
        );
        assert_eq!(
            decide(&row, INSERTED, true, &[other], &[], false),
            Decision::Drop
        );
        assert_eq!(
            decide(&row, INSERTED, false, &both, &[], false),
            Decision::Drop
        );
    }

    #[test]
    fn a_long_title_is_cut_to_120_characters() {
        let mut row = event(NotificationKind::Finished);
        row.row.title = "é".repeat(250) + &"日本".repeat(125);
        let Decision::Send(alerts) = away(&row, &[], false) else {
            panic!("the row didn't alert");
        };
        assert_eq!(alerts[0].title, "é".repeat(120));
    }
}
