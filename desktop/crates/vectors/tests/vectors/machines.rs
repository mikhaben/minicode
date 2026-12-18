use super::*;

fn link_state(value: &Value) -> Result<LinkState, String> {
    let text = |name: &str| {
        value[name]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("status.{name} is not a string"))
    };
    match value["kind"].as_str() {
        Some("connecting") => Ok(LinkState::Connecting),
        Some("open") => Ok(LinkState::Open),
        Some("reconnecting") => Ok(LinkState::Reconnecting {
            attempt: u32::try_from(whole_field(value, "attempt")?)
                .map_err(|error| error.to_string())?,
            message: value["lastError"]["message"]
                .as_str()
                .ok_or("status.lastError.message is not a string")?
                .to_owned(),
        }),
        Some("failed") => Ok(LinkState::Failed {
            reason: text("reason")?,
            message: text("message")?,
        }),
        other => Err(format!("status.kind is not a host status: {other:?}")),
    }
}

fn optional_whole(value: &Value, name: &str) -> Result<Option<i64>, String> {
    match &value[name] {
        Value::Null => Ok(None),
        other => other
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("{name} is not a whole number: {other}")),
    }
}

pub(super) fn optional_text(value: &Value, name: &str) -> Result<Option<String>, String> {
    match &value[name] {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        other => Err(format!("{name} is not a string: {other}")),
    }
}

fn status_kind_name(kind: MachineStatusKind) -> &'static str {
    kind.as_str()
}

fn status_kind_of(text: &str) -> Result<MachineStatusKind, String> {
    MachineStatusKind::ALL
        .into_iter()
        .find(|kind| kind.as_str() == text)
        .ok_or_else(|| format!("not a machine status kind: {text}"))
}

fn connection_state(value: &Value) -> Result<ConnectionState, String> {
    Ok(match value["kind"].as_str() {
        Some("connected") => ConnectionState::Connected,
        Some("disconnected") => ConnectionState::Disconnected,
        Some("unpaired") => ConnectionState::Unpaired,
        Some("reset") => ConnectionState::Reset,
        Some("needs-sign-in") => ConnectionState::NeedsSignIn,
        Some("sign-in-refused") => ConnectionState::SignInRefused,
        Some("connecting") => ConnectionState::Connecting {
            progress: match value["progress"].as_str() {
                None => None,
                Some("Connecting") => Some(Progress::Connecting),
                Some("Reconnecting") => Some(Progress::Reconnecting),
                Some("Updating") => Some(Progress::Updating),
                Some("Checking") => Some(Progress::Checking),
                Some(other) => return Err(format!("not a progress: {other}")),
            },
        },
        Some("offline") => ConnectionState::Offline(Offline {
            attempt: optional_whole(value, "attempt")?
                .map(u32::try_from)
                .transpose()
                .map_err(|error| error.to_string())?,
            last_seen: optional_whole(value, "lastSeen")?,
            message: optional_text(value, "message")?,
            network_down: value["network"] == json!(false),
            through: optional_text(value, "through")?,
            update: match value["update"].as_str() {
                None => None,
                Some("app") => Some(UpdateNeeded::App),
                Some("backend") => Some(UpdateNeeded::Backend),
                Some("both") => Some(UpdateNeeded::Both),
                Some(other) => return Err(format!("not an update: {other}")),
            },
        }),
        other => Err(format!("not a connection state: {other:?}"))?,
    })
}

fn shown_state(state: &ConnectionState) -> Value {
    let kind = |kind: &str| json!({ "kind": kind });
    match state {
        ConnectionState::Connected => kind("connected"),
        ConnectionState::Disconnected => kind("disconnected"),
        ConnectionState::Unpaired => kind("unpaired"),
        ConnectionState::Reset => kind("reset"),
        ConnectionState::NeedsSignIn => kind("needs-sign-in"),
        ConnectionState::SignInRefused => kind("sign-in-refused"),
        ConnectionState::Connecting { progress } => {
            let mut shown = kind("connecting");
            if let Some(progress) = progress {
                shown["progress"] = json!(match progress {
                    Progress::Checking => "Checking",
                    Progress::Connecting => "Connecting",
                    Progress::Reconnecting => "Reconnecting",
                    Progress::Updating => "Updating",
                });
            }
            shown
        }
        ConnectionState::Offline(offline) => {
            let mut shown = kind("offline");
            if let Some(attempt) = offline.attempt {
                shown["attempt"] = json!(attempt);
            }
            if let Some(seen) = offline.last_seen {
                shown["lastSeen"] = json!(seen);
            }
            if let Some(message) = &offline.message {
                shown["message"] = json!(message);
            }
            if offline.network_down {
                shown["network"] = json!(false);
            }
            if let Some(through) = &offline.through {
                shown["through"] = json!(through);
            }
            if let Some(update) = offline.update {
                shown["update"] = json!(match update {
                    UpdateNeeded::App => "app",
                    UpdateNeeded::Backend => "backend",
                    UpdateNeeded::Both => "both",
                });
            }
            shown
        }
    }
}

fn shown_action(action: Option<BannerAction>) -> Option<Value> {
    action.map(|action| json!({ "kind": action.as_str(), "label": action.label() }))
}

pub(super) fn machine_status_kind_cases(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let grace = match &input["grace"] {
            Value::Null => None,
            Value::Bool(grace) => Some(*grace),
            other => return Err(format!("input.grace is not a boolean: {other}")),
        };
        Ok(json!(status_kind_name(machine_status_kind(
            &link_state(&input["status"])?,
            grace
        ))))
    })
}

pub(super) fn machine_status_words(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let kind = status_kind_of(text_field(input, "kind")?)?;
        Ok(json!({ "word": kind.word(), "title": kind.title(text_field(input, "name")?) }))
    })
}

pub(super) fn machine_status_duration(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(machine_duration(whole_field(input, "milliseconds")?)))
    })
}

pub(super) fn machine_status_timings(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |_| {
        Ok(json!({
            "connectingShownAfterMs": CONNECTING_SHOWN_AFTER_MS,
            "connectingShownForMs": CONNECTING_SHOWN_FOR_MS,
        }))
    })
}

pub(super) fn machine_status_daemon_state(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let connection = MachineConnection {
            status: link_state(&input["status"])?,
            last_seen: optional_whole(input, "lastSeen")?,
            grace: flag(input, "grace")?,
            slow: flag(input, "slow")?,
            checking: false,
            network: flag(input, "network")?,
        };
        Ok(shown_state(&unheld_daemon_state(&connection)))
    })
}

pub(super) fn machine_status_state_words(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let state = connection_state(&input["state"])?;
        let tone = match connection_tone(&state) {
            ConnectionTone::On => "on",
            ConnectionTone::Pending => "pending",
            ConnectionTone::Failed => "failed",
            ConnectionTone::Off => "off",
        };
        Ok(json!({
            "kind": status_kind_name(connection_status_kind(&state)),
            "word": connection_word(&state),
            "shown": connection_shown(&state),
            "tone": tone,
        }))
    })
}

fn shown_info(info: &BannerInfo) -> Value {
    let mut shown = json!({
        "tone": match info.tone { BannerTone::Warn => "warn", BannerTone::Info => "info" },
        "title": info.title,
    });
    if let Some(detail) = &info.detail {
        shown["detail"] = json!(detail);
    }
    if info.busy {
        shown["busy"] = json!(true);
    }
    if let Some(action) = shown_action(info.action) {
        shown["action"] = action;
    }
    shown
}

fn with_context<T>(
    input: &Value,
    run: impl FnOnce(&BannerContext) -> Result<T, String>,
) -> Result<T, String> {
    let (tz, text) = zoned(input)?;
    let context = BannerContext {
        clock: Clock {
            now_ms: whole_field(input, "now")?,
            tz: &tz,
            text: &text,
        },
        device: text_field(input, "device")?,
        saved_at_ms: optional_whole(input, "savedAt")?,
    };
    run(&context)
}

pub(super) fn machine_status_status_text(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let clock = Clock {
            now_ms: whole_field(input, "now")?,
            tz: &tz,
            text: &text,
        };
        Ok(json!(machine_status_text(
            status_kind_of(text_field(input, "kind")?)?,
            optional_whole(input, "startedAt")?,
            optional_whole(input, "lastSeen")?,
            &clock
        )))
    })
}

pub(super) fn machine_status_banner_info(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let state = connection_state(&input["state"])?;
        with_context(input, |context| {
            Ok(banner_info(text_field(input, "name")?, &state, context)
                .map_or(Value::Null, |info| shown_info(&info)))
        })
    })
}

fn shown_line(line: &ConnectionLine) -> Value {
    let mut shown = json!({ "word": line.word });
    if let Some(detail) = &line.detail {
        shown["detail"] = json!(detail);
    }
    if let Some(action) = shown_action(line.action) {
        shown["action"] = action;
    }
    shown
}

pub(super) fn machine_status_connection_line(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let state = connection_state(&input["state"])?;
        with_context(input, |context| {
            Ok(connection_line(&state, context).map_or(Value::Null, |line| shown_line(&line)))
        })
    })
}

pub(super) fn machine_status_banners(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let entries = input["machines"]
            .as_array()
            .ok_or("input.machines is not a list")?;
        let states = entries
            .iter()
            .map(|entry| connection_state(&entry["state"]))
            .collect::<Result<Vec<_>, _>>()?;
        let machines = entries
            .iter()
            .zip(&states)
            .map(|(entry, state)| {
                Ok(BannerMachine {
                    machine: text_field(entry, "machine")?,
                    name: text_field(entry, "name")?,
                    state,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let listed: Option<HashSet<String>> = match &input["listed"] {
            Value::Null => None,
            other => Some(typed(other, "list of machine ids")?),
        };
        let device_card = input["deviceCard"] != json!(false);
        with_context(input, |context| {
            let banners = machine_banners(&machines, context, listed.as_ref(), device_card);
            Ok(Value::Array(
                banners
                    .iter()
                    .map(|banner| match banner {
                        MachineBanner::Machine { machine, info } => {
                            json!({ "kind": "machine", "machine": machine, "info": shown_info(info) })
                        }
                        MachineBanner::Device { info } => {
                            json!({ "kind": "device", "info": shown_info(info) })
                        }
                        MachineBanner::Group {
                            info,
                            rows,
                            retry_all,
                        } => {
                            let rows: Vec<Value> = rows
                                .iter()
                                .map(|row| {
                                    let mut shown = json!({ "machine": row.machine, "name": row.name, "word": row.word });
                                    if let Some(detail) = &row.detail {
                                        shown["detail"] = json!(detail);
                                    }
                                    if row.busy {
                                        shown["busy"] = json!(true);
                                    }
                                    if let Some(action) = shown_action(row.action) {
                                        shown["action"] = action;
                                    }
                                    shown
                                })
                                .collect();
                            let mut shown = json!({ "kind": "group", "info": shown_info(info), "rows": rows });
                            if let Some(retry_all) = retry_all {
                                shown["retryAll"] = json!(retry_all);
                            }
                            shown
                        }
                    })
                    .collect(),
            ))
        })
    })
}

pub(super) fn machine_storage_notice(cases: &Value) -> Result<(), String> {
    use minicode_app_client::rules::machine_storage::storage_notice;
    pure_cases(cases, |input| {
        let storage = match &input["storage"] {
            Value::Null => None,
            other => Some(
                serde_json::from_value::<minicode_protocol::backend::MachineStorage>(other.clone())
                    .map_err(|error| format!("storage: {error}"))?,
            ),
        };
        Ok(
            storage_notice(text_field(input, "name")?, storage.as_ref()).map_or(
                Value::Null,
                |notice| {
                    json!({
                        "level": notice.level,
                        "title": notice.title,
                        "detail": notice.detail,
                        "dismissible": notice.dismissible,
                    })
                },
            ),
        )
    })
}
