use std::collections::{HashMap, HashSet};
#[path = "notices/mod.rs"]
pub mod cards;

use minicode_app_client::rules::machine_status::{
    BannerAction, BannerContext, BannerInfo, BannerMachine, BannerTone, ConnectionState,
    MachineBanner, Progress, connection_line, machine_banners,
};

pub const DEVICE_WORD: &str = "Mac";
pub const THIS_COMPUTER: &str = "This Mac";
pub const CLOSE_AFTER_MS: i64 = 4_000;
pub const SECOND_MS: i64 = 1_000;

pub struct Entry {
    pub machine: String,
    pub name: String,
    pub state: ConnectionState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub machine: String,
    pub name: String,
    pub word: Option<&'static str>,
    pub detail: Option<String>,
    pub busy: Option<&'static str>,
    pub action: Option<BannerAction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Trouble {
        title: String,
        tone: BannerTone,
        rows: Vec<Row>,
        connected: Vec<String>,
        retry_all: Option<Vec<String>>,
        dismiss_disabled: bool,
        key: String,
    },
    Connected {
        names: Vec<String>,
        closing_in_s: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Held {
    info: BannerInfo,
    machines: Vec<String>,
    single: bool,
}

#[derive(Default)]
pub struct NoticeState {
    dismissed: Option<String>,
    held: Option<Held>,
    seen: HashSet<String>,
    recovered: HashMap<String, i64>,
    listed: HashSet<String>,
}

fn state_key(state: &ConnectionState) -> String {
    let kind = match state {
        ConnectionState::Connected => "connected",
        ConnectionState::Disconnected => "disconnected",
        ConnectionState::Unpaired => "unpaired",
        ConnectionState::Reset => "reset",
        ConnectionState::NeedsSignIn => "needs-sign-in",
        ConnectionState::SignInRefused => "sign-in-refused",
        ConnectionState::Offline(_) => "offline",
        ConnectionState::Connecting { progress } => {
            return format!("connecting:{}", progress.map(progress_word).unwrap_or(""));
        }
    };
    format!("{kind}:")
}

fn progress_word(progress: Progress) -> &'static str {
    match progress {
        Progress::Checking => "Checking connection",
        Progress::Connecting => "Connecting",
        Progress::Reconnecting => "Reconnecting",
        Progress::Updating => "Updating",
    }
}

fn is_connecting(state: &ConnectionState) -> bool {
    matches!(state, ConnectionState::Connecting { .. })
}

fn banner_parts(banner: &MachineBanner) -> (&BannerInfo, Vec<String>) {
    match banner {
        MachineBanner::Machine { machine, info } => (info, vec![machine.clone()]),
        MachineBanner::Group { info, rows, .. } => {
            (info, rows.iter().map(|row| row.machine.clone()).collect())
        }
        MachineBanner::Device { info } => (info, Vec::new()),
    }
}

impl NoticeState {
    pub fn dismiss(&mut self, key: String) {
        self.dismissed = Some(key);
    }

    pub fn close_recovered(&mut self) {
        self.recovered.clear();
    }

    pub fn counting_down(&self) -> bool {
        !self.recovered.is_empty()
    }

    pub fn step(
        &mut self,
        entries: &[Entry],
        context: &BannerContext,
        now_ms: i64,
    ) -> Option<View> {
        let state_of = |machine: &str| {
            entries
                .iter()
                .find(|entry| entry.machine == machine)
                .map(|entry| &entry.state)
        };
        let banner_entries = entries
            .iter()
            .map(|entry| BannerMachine {
                machine: &entry.machine,
                name: &entry.name,
                state: &entry.state,
            })
            .collect::<Vec<_>>();
        let lead = machine_banners(&banner_entries, context, Some(&self.listed), false)
            .into_iter()
            .next();
        let row_ids = lead
            .as_ref()
            .map(|lead| banner_parts(lead).1)
            .unwrap_or_default();
        let key = row_ids
            .iter()
            .filter_map(|id| state_of(id).map(|state| format!("{id}={}", state_key(state))))
            .collect::<Vec<_>>()
            .join(",");
        self.listed = match &lead {
            Some(MachineBanner::Group { .. }) => row_ids.iter().cloned().collect(),
            _ => HashSet::new(),
        };
        let settled = lead.as_ref().filter(|lead| !banner_parts(lead).0.busy);
        let hidden = settled.is_some() && self.dismissed.as_deref() == Some(key.as_str());
        let redialing = settled.is_none()
            && self.held.as_ref().is_some_and(|held| {
                held.machines
                    .iter()
                    .all(|id| state_of(id).is_some_and(is_connecting))
            });
        let next_held = match settled {
            Some(lead) if !hidden => Some(Held {
                info: banner_parts(lead).0.clone(),
                machines: row_ids.clone(),
                single: matches!(lead, MachineBanner::Machine { .. }),
            }),
            _ if redialing => self.held.clone(),
            _ => None,
        };
        let retry_all = match settled {
            Some(MachineBanner::Group { retry_all, .. }) => retry_all.clone(),
            _ => None,
        };
        self.held = next_held.clone();

        let connected = |id: &String| state_of(id) == Some(&ConnectionState::Connected);
        let back = self
            .seen
            .iter()
            .filter(|id| connected(id))
            .cloned()
            .collect::<Vec<_>>();
        self.seen
            .retain(|id| state_of(id).is_some_and(|state| *state != ConnectionState::Connected));
        if settled.is_some() && !hidden {
            self.seen.extend(row_ids.iter().cloned());
        }
        self.recovered.retain(|id, _| connected(id));
        for id in back {
            self.recovered.insert(id, now_ms);
        }
        let Some(held) = next_held else {
            let first = self.recovered.values().min().copied()?;
            if hidden {
                return None;
            }
            let left = first + CLOSE_AFTER_MS - now_ms;
            if left <= 0 {
                self.recovered.clear();
                return None;
            }
            return Some(View::Connected {
                names: self.recovered_names(entries),
                closing_in_s: (left + SECOND_MS - 1) / SECOND_MS,
            });
        };
        self.recovered.retain(|_, at| now_ms - *at < CLOSE_AFTER_MS);
        let shown = if settled.is_some() {
            row_ids.clone()
        } else {
            held.machines.clone()
        };
        let rows = shown
            .iter()
            .filter_map(|id| entries.iter().find(|entry| &entry.machine == id))
            .map(|entry| {
                let line = connection_line(&entry.state, context);
                let busy = match &entry.state {
                    ConnectionState::Connecting { progress } => {
                        Some(progress.map(progress_word).unwrap_or("Reconnecting"))
                    }
                    _ => None,
                };
                let single = held
                    .single
                    .then(|| held.info.detail.clone().unwrap_or_default());
                Row {
                    machine: entry.machine.clone(),
                    name: entry.name.clone(),
                    word: if single.is_none() {
                        line.as_ref().map(|line| line.word)
                    } else {
                        None
                    },
                    detail: single
                        .or_else(|| line.as_ref().and_then(|line| line.detail.clone()))
                        .filter(|detail| !detail.is_empty()),
                    busy,
                    action: line.and_then(|line| line.action),
                }
            })
            .collect();
        Some(View::Trouble {
            title: held.info.title,
            tone: held.info.tone,
            rows,
            connected: self.recovered_names(entries),
            retry_all,
            dismiss_disabled: redialing,
            key,
        })
    }

    fn recovered_names(&self, entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .filter(|entry| self.recovered.contains_key(&entry.machine))
            .map(|entry| entry.name.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;
    use minicode_app_client::rules::machine_status::{Clock, Offline};
    use minicode_platform::date::SystemDateText;

    use super::*;

    const LOCAL: &str = "local";

    fn entry(state: ConnectionState) -> Vec<Entry> {
        vec![Entry {
            machine: LOCAL.into(),
            name: THIS_COMPUTER.into(),
            state,
        }]
    }

    fn step(notice: &mut NoticeState, state: ConnectionState, now_ms: i64) -> Option<View> {
        let text = SystemDateText::new(Some("en-US"));
        let context = BannerContext {
            clock: Clock {
                now_ms,
                tz: &TimeZone::UTC,
                text: &text,
            },
            device: DEVICE_WORD,
            saved_at_ms: None,
        };
        notice.step(&entry(state), &context, now_ms)
    }

    fn offline(attempt: u32) -> ConnectionState {
        ConnectionState::Offline(Offline {
            attempt: Some(attempt),
            message: Some("connection refused".into()),
            ..Offline::default()
        })
    }

    fn title(view: &Option<View>) -> Option<&str> {
        match view {
            Some(View::Trouble { title, .. }) => Some(title),
            _ => None,
        }
    }

    #[test]
    fn a_dial_inside_its_grace_says_nothing_and_an_outage_past_it_says_its_state_and_retry() {
        let mut notice = NoticeState::default();
        assert_eq!(
            step(
                &mut notice,
                ConnectionState::Connecting { progress: None },
                0
            ),
            None
        );
        let shown = step(&mut notice, offline(3), 10_000);
        let Some(View::Trouble { rows, tone, .. }) = &shown else {
            panic!("expected a trouble notice, got {shown:?}");
        };
        assert_eq!(title(&shown), Some("This Mac is offline"));
        assert_eq!(*tone, BannerTone::Warn);
        assert_eq!(rows[0].action, Some(BannerAction::Retry));
        assert_eq!(rows[0].detail.as_deref(), Some("Reconnecting · attempt 3"));
    }

    #[test]
    fn a_dismissed_outage_stays_hidden_until_its_state_changes() {
        let mut notice = NoticeState::default();
        let Some(View::Trouble { key, .. }) = step(&mut notice, offline(1), 0) else {
            panic!("expected a trouble notice");
        };
        notice.dismiss(key);
        assert_eq!(step(&mut notice, offline(2), 1_000), None);
        let unpaired = step(&mut notice, ConnectionState::Unpaired, 2_000);
        assert_eq!(title(&unpaired), Some("This Mac needs pairing"));
    }

    #[test]
    fn a_seen_outage_ends_in_connected_which_closes_itself() {
        let mut notice = NoticeState::default();
        assert!(step(&mut notice, offline(1), 0).is_some());
        let redial = step(
            &mut notice,
            ConnectionState::Connecting {
                progress: Some(Progress::Reconnecting),
            },
            1_000,
        );
        let Some(View::Trouble {
            rows,
            dismiss_disabled,
            ..
        }) = &redial
        else {
            panic!("expected the outage held through the redial, got {redial:?}");
        };
        assert_eq!(title(&redial), Some("This Mac is offline"));
        assert_eq!(rows[0].busy, Some("Reconnecting"));
        assert!(dismiss_disabled);
        assert_eq!(
            step(&mut notice, ConnectionState::Connected, 2_000),
            Some(View::Connected {
                names: vec![THIS_COMPUTER.into()],
                closing_in_s: 4
            })
        );
        assert_eq!(step(&mut notice, ConnectionState::Connected, 6_000), None);
    }
}
