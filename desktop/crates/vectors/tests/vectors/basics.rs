use super::*;

pub(super) fn remote_model_settings(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let saved = typed(&input["saved"], "saved settings")?;
        Ok(json!(
            minicode_app_client::rules::remote_models::remote_settings(
                None,
                text_field(input, "provider")?,
                text_field(input, "modelId")?,
                &saved
            )
        ))
    })
}

pub(super) fn folder_save_problem(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(
            minicode_app_client::rules::accounts::folder_save_problem(
                input["reason"].as_str(),
                text_field(input, "message")?
            )
        ))
    })
}

pub(super) fn provider_tints(cases: &Value) -> Result<(), String> {
    for case in cases.as_array().ok_or("provider tint cases")? {
        let harness = case["input"].as_str().ok_or("provider id")?;
        let expected = case["output"]
            .as_str()
            .ok_or("provider RGB")?
            .split_whitespace()
            .map(str::parse::<f64>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        let actual = channels(minicode_theme::provider_tint(harness));
        if expected.len() != 3 || !close(actual, [expected[0], expected[1], expected[2], 1.]) {
            return Err(format!("{harness}: {actual:?} != {expected:?}"));
        }
    }
    Ok(())
}

fn knob<T: TryFrom<u64>>(input: &Value, name: &str) -> Result<T, String> {
    input[name]
        .as_u64()
        .and_then(|value| T::try_from(value).ok())
        .ok_or_else(|| {
            format!(
                "input.{name} is not a whole number in range: {}",
                input[name]
            )
        })
}

pub(super) fn appearance(input: &Value) -> Result<Appearance, String> {
    let accent = match &input["accent"] {
        Value::Null => None,
        Value::String(text) => {
            Some(Rgb::parse(text).ok_or_else(|| format!("input.accent is not #rrggbb: {text}"))?)
        }
        other => {
            return Err(format!(
                "input.accent is neither null nor a string: {other}"
            ));
        }
    };
    Ok(Appearance {
        hue: knob(input, "hue")?,
        saturation: knob(input, "saturation")?,
        lightness: knob(input, "lightness")?,
        accent,
    })
}

fn parse_css(text: &str) -> Option<[f64; 4]> {
    if text.starts_with('#') {
        let rgb = Rgb::parse(text)?;
        return Some([f64::from(rgb.r), f64::from(rgb.g), f64::from(rgb.b), 1.]);
    }
    let (body, has_alpha) = if let Some(body) = text.strip_prefix("rgba(") {
        (body, true)
    } else {
        (text.strip_prefix("rgb(")?, false)
    };
    let parts: Vec<f64> = body
        .strip_suffix(')')?
        .split(',')
        .map(|part| part.trim().parse().ok())
        .collect::<Option<_>>()?;
    match (parts.as_slice(), has_alpha) {
        ([r, g, b], false) => Some([*r, *g, *b, 1.]),
        ([r, g, b, a], true) => Some([*r, *g, *b, *a]),
        _ => None,
    }
}

fn channels(color: Hsla) -> [f64; 4] {
    let Rgba { r, g, b, a } = color.into();
    [
        f64::from(r) * 255.,
        f64::from(g) * 255.,
        f64::from(b) * 255.,
        f64::from(a),
    ]
}

pub(super) fn shown(color: [f64; 4]) -> String {
    format!(
        "rgba({:.2}, {:.2}, {:.2}, {:.4})",
        color[0], color[1], color[2], color[3]
    )
}

pub(super) fn close(rust: [f64; 4], ts: [f64; 4]) -> bool {
    let rgb = (0..3).all(|i| (rust[i] - ts[i]).abs() <= CHANNEL_TOLERANCE);
    rgb && (rust[3] - ts[3]).abs() * 255. <= CHANNEL_TOLERANCE
}

pub(super) fn theme_derive(cases: &Value) -> Result<(), String> {
    let cases = cases.as_array().ok_or("the vector file is not an array")?;
    if cases.is_empty() {
        return Err("the vector file has no cases".into());
    }
    let mut problems = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let input = &case["input"];
        let label = format!("case {index} {input}");
        let theme = derive_theme(&appearance(input).map_err(|error| format!("{label}: {error}"))?);
        let rust: BTreeMap<&str, Hsla> = theme.tokens().collect();
        let output = case["output"]
            .as_object()
            .ok_or_else(|| format!("{label}: output is not an object"))?;
        for (name, value) in output {
            let Some(text) = value.as_str() else {
                problems.push(format!("{label}: {name} is not a string"));
                continue;
            };
            let Some(ts) = parse_css(text) else {
                problems.push(format!("{label}: {name} is not a CSS colour: {text}"));
                continue;
            };
            match rust.get(name.as_str()) {
                None => problems.push(format!("{label}: Theme has no token {name}")),
                Some(color) if !close(channels(*color), ts) => problems.push(format!(
                    "{label}: {name} is {} in Rust, {text} in TS",
                    shown(channels(*color))
                )),
                Some(_) => {}
            }
        }
        for name in rust.keys().filter(|name| !output.contains_key(**name)) {
            problems.push(format!("{label}: TS deriveTheme has no token {name}"));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

pub(super) fn pure_cases(
    cases: &Value,
    run: impl Fn(&Value) -> Result<Value, String>,
) -> Result<(), String> {
    typed_cases(cases, |output| Ok(output.clone()), run)
}

fn path_pattern(path: &str) -> String {
    let mut pattern = String::with_capacity(path.len());
    let mut in_index = false;
    for character in path.chars() {
        match character {
            '[' => {
                in_index = true;
                pattern.push('[');
            }
            ']' => {
                in_index = false;
                pattern.push(']');
            }
            _ if in_index => {}
            _ => pattern.push(character),
        }
    }
    pattern
}

fn dropped_field(
    ts: &Value,
    compared: &Value,
    at: &str,
    omits: &[(&str, &str)],
    used: &mut [usize],
) -> Option<String> {
    match (ts, compared) {
        (Value::Null, _) => None,
        (Value::Object(fields), Value::Object(kept)) => fields.iter().find_map(|(name, value)| {
            let path = format!("{at}.{name}");
            match kept.get(name) {
                Some(kept) => dropped_field(value, kept, &path, omits, used),
                None => {
                    let pattern = path_pattern(&path);
                    let ts_json = value.to_string();
                    match omits
                        .iter()
                        .position(|&(omitted, as_json)| omitted == pattern && as_json == ts_json)
                    {
                        Some(entry) => {
                            used[entry] += 1;
                            None
                        }
                        None => Some(format!("{path} = {ts_json}")),
                    }
                }
            }
        }),
        (Value::Array(items), Value::Array(kept)) if items.len() == kept.len() => items
            .iter()
            .zip(kept)
            .enumerate()
            .find_map(|(index, (item, kept))| {
                dropped_field(item, kept, &format!("{at}[{index}]"), omits, used)
            }),
        (Value::Number(ts), Value::Number(kept)) if ts.as_f64() == kept.as_f64() => None,
        (ts, kept) if ts == kept => None,
        (ts, kept) => Some(format!("{at} = {ts} became {kept}")),
    }
}

fn kept_whole_omitting(
    ts: &Value,
    compared: Value,
    omits: &[(&str, &str)],
    used: &mut [usize],
) -> Result<Value, String> {
    match dropped_field(ts, &compared, "output", omits, used) {
        Some(field) => Err(format!(
            "the Rust reader drops TS {field} before comparing; read it, compare it raw or list the omission"
        )),
        None => Ok(compared),
    }
}

pub(super) fn kept_whole(ts: &Value, compared: Value) -> Result<Value, String> {
    kept_whole_omitting(ts, compared, &[], &mut [])
}

pub(super) fn typed_cases(
    cases: &Value,
    expected: impl Fn(&Value) -> Result<Value, String>,
    run: impl Fn(&Value) -> Result<Value, String>,
) -> Result<(), String> {
    typed_cases_omitting(cases, &[], expected, run)
}

pub(super) fn typed_cases_omitting(
    cases: &Value,
    omits: &[(&str, &str)],
    expected: impl Fn(&Value) -> Result<Value, String>,
    run: impl Fn(&Value) -> Result<Value, String>,
) -> Result<(), String> {
    let used = RefCell::new(vec![0; omits.len()]);
    projected_cases(
        cases,
        |output| {
            expected(output)
                .and_then(|ts| kept_whole_omitting(output, ts, omits, &mut used.borrow_mut()))
        },
        run,
    )?;
    let unused: Vec<String> = omits
        .iter()
        .zip(used.into_inner())
        .filter(|&(_, count)| count == 0)
        .map(|((path, value), _)| format!("{path} = {value}"))
        .collect();
    if unused.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "listed omissions never occur, remove them: {}",
            unused.join(", ")
        ))
    }
}

pub(super) fn projected_cases(
    cases: &Value,
    expected: impl Fn(&Value) -> Result<Value, String>,
    run: impl Fn(&Value) -> Result<Value, String>,
) -> Result<(), String> {
    let cases = cases.as_array().ok_or("the vector file is not an array")?;
    if cases.is_empty() {
        return Err("the vector file has no cases".into());
    }
    let problems: Vec<String> = cases
        .iter()
        .enumerate()
        .filter_map(|(index, case)| {
            let input = &case["input"];
            match expected(&case["output"]).and_then(|ts| Ok((run(input)?, ts))) {
                Ok((rust, ts)) if rust == ts => None,
                Ok((rust, ts)) => Some(format!(
                    "case {index} {input}: Rust gives {rust}, TS gives {ts}"
                )),
                Err(error) => Some(format!("case {index} {input}: {error}")),
            }
        })
        .collect();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

pub(super) fn text_field<'a>(input: &'a Value, name: &str) -> Result<&'a str, String> {
    input[name]
        .as_str()
        .ok_or_else(|| format!("input.{name} is not a string"))
}

pub(super) fn whole_field(input: &Value, name: &str) -> Result<i64, String> {
    input[name]
        .as_i64()
        .ok_or_else(|| format!("input.{name} is not a whole number"))
}

pub(super) fn flag(input: &Value, name: &str) -> Result<bool, String> {
    match &input[name] {
        Value::Null => Ok(false),
        Value::Bool(value) => Ok(*value),
        other => Err(format!("input.{name} is not a boolean: {other}")),
    }
}

pub(super) fn skills_slash_token_at(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let cursor = usize::try_from(whole_field(input, "cursor")?.max(0))
            .map_err(|error| error.to_string())?;
        let token = slash_token_at(text_field(input, "text")?, cursor, flag(input, "native")?);
        Ok(token.map_or(
            Value::Null,
            |token| json!({ "start": token.start, "end": token.end, "query": token.query }),
        ))
    })
}

pub(super) fn skills_is_markdown_blockquote_position(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let position =
            isize::try_from(whole_field(input, "position")?).map_err(|error| error.to_string())?;
        Ok(Value::Bool(is_markdown_blockquote_position(
            text_field(input, "text")?,
            position,
        )))
    })
}

fn slash_kind(text: &str) -> Result<SlashKind, String> {
    match text {
        "command" => Ok(SlashKind::Command),
        "skill" => Ok(SlashKind::Skill),
        other => Err(format!("unknown slash kind {other}")),
    }
}

pub(super) fn skills_slash_text_parts(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let kinds = input["kinds"]
            .as_array()
            .ok_or("input.kinds is not an array")?
            .iter()
            .map(|pair| {
                let name = pair[0].as_str().ok_or("a kind's name is not a string")?;
                let kind = slash_kind(pair[1].as_str().ok_or("a kind is not a string")?)?;
                Ok((name.to_owned(), kind))
            })
            .collect::<Result<HashMap<_, _>, String>>()?;
        let parts = slash_text_parts(text_field(input, "text")?, &kinds);
        Ok(Value::Array(
            parts
                .into_iter()
                .map(|part| match part.kind {
                    Some(SlashKind::Command) => json!({ "text": part.text, "kind": "command" }),
                    Some(SlashKind::Skill) => json!({ "text": part.text, "kind": "skill" }),
                    None => json!({ "text": part.text }),
                })
                .collect(),
        ))
    })
}

pub(super) fn composer_action_primary(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let action = composer_primary_action(ComposerPrimaryInput {
            undo_pending: flag(input, "undoPending")?,
            disabled: flag(input, "disabled")?,
            send_disabled: flag(input, "sendDisabled")?,
            busy: flag(input, "busy")?,
            waiting: flag(input, "waiting")?,
            has_value: flag(input, "hasValue")?,
            allow_busy_submit: flag(input, "allowBusySubmit")?,
        });
        Ok(Value::String(action.as_str().to_owned()))
    })
}

pub(super) fn summary(value: &Value) -> Result<HostSessionSummary, String> {
    serde_json::from_value(value.clone()).map_err(|error| format!("not a session summary: {error}"))
}

fn summaries(value: &Value) -> Result<Vec<HostSessionSummary>, String> {
    value
        .as_array()
        .ok_or("not an array of session summaries")?
        .iter()
        .map(summary)
        .collect()
}

pub(super) fn session_list_row_status(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let session = summary(input)?;
        Ok(json!({
            "status": session_row_status(&session).as_str(),
            "unseen": is_unseen(&session),
            "busy": is_session_busy(&session, false),
        }))
    })
}

fn row_status(text: &str) -> Result<SessionRowStatus, String> {
    Ok(match text {
        "needs" => SessionRowStatus::Needs,
        "failed" => SessionRowStatus::Failed,
        "unseen" => SessionRowStatus::Unseen,
        "working" => SessionRowStatus::Working,
        "sending" => SessionRowStatus::Sending,
        "background" => SessionRowStatus::Background,
        "idle" => SessionRowStatus::Idle,
        other => return Err(format!("unknown row status {other}")),
    })
}

pub(super) fn session_list_row_indicator(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let agents = u32::try_from(whole_field(input, "agentsRunning")?)
            .map_err(|error| error.to_string())?;
        let indicator = session_row_indicator(
            row_status(text_field(input, "status")?)?,
            agents,
            flag(input, "draft")?,
        );
        Ok(match indicator.label {
            Some(label) => json!({ "kind": indicator.kind.as_str(), "label": label }),
            None => json!({ "kind": indicator.kind.as_str() }),
        })
    })
}

fn order_entry(value: &Value) -> Result<OrderEntry<'_>, String> {
    Ok(OrderEntry {
        key: text_field(value, "id")?,
        pinned: flag(value, "pinned")?,
        updated_at: whole_field(value, "updatedAt")?,
        priority: u8::try_from(whole_field(value, "priority")?)
            .map_err(|error| error.to_string())?,
    })
}

fn shown_places(places: &SessionPlaces) -> Value {
    let sorted: BTreeMap<&String, Value> = places
        .iter()
        .map(|(key, place)| {
            let mut shown = json!({ "priority": place.priority, "index": place.index });
            if let Some(left) = place.left {
                shown["left"] =
                    json!({ "priority": left.priority, "index": left.index, "at": left.at });
            }
            (key, shown)
        })
        .collect();
    json!(sorted)
}

pub(super) fn session_list_order(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let mut places = SessionPlaces::new();
        let steps = input["steps"]
            .as_array()
            .ok_or("input.steps is not an array")?;
        let mut shown = Vec::new();
        for step in steps {
            let now = whole_field(step, "now")?;
            let entries = step["entries"]
                .as_array()
                .ok_or("a step's entries are not an array")?
                .iter()
                .map(order_entry)
                .collect::<Result<Vec<_>, String>>()?;
            let order = order_sessions_by_priority(&entries, &places, now);
            places = session_places(order.iter().map(|&index| &entries[index]), &places, now);
            shown.push(json!({
                "ordered": order.iter().map(|&index| entries[index].key).collect::<Vec<_>>(),
                "places": shown_places(&places),
            }));
        }
        Ok(Value::Array(shown))
    })
}

pub(super) fn session_list_activity_order(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let sessions = summaries(&input["sessions"])?;
        let pinned = input["pinned"]
            .as_array()
            .ok_or("input.pinned is not an array")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        let entries = sessions
            .iter()
            .map(|session| ActivityEntry {
                key: &session.id,
                pinned: pinned.contains(&session.id.as_str()),
                activity_at: session_activity_at(session),
                user_input_at: None,
                priority: status_priority(session_row_status(session)),
                waiting: false,
            })
            .collect::<Vec<_>>();
        let activity: BTreeMap<&str, i64> = entries
            .iter()
            .map(|entry| (entry.key, entry.activity_at))
            .collect();
        Ok(json!({
            "activity": activity,
            "ordered": order_sessions_by_activity(&entries)
                .iter()
                .map(|&index| entries[index].key)
                .collect::<Vec<_>>(),
        }))
    })
}

pub(super) fn session_list_working_order(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let mut keys = WorkingKeys::new();
        let mut outputs = Vec::new();
        for step in input["steps"]
            .as_array()
            .ok_or("input.steps is not an array")?
        {
            let sessions = summaries(step)?;
            let mut entries = sessions
                .iter()
                .map(|session| ActivityEntry {
                    key: &session.id,
                    pinned: false,
                    activity_at: session_activity_at(session),
                    user_input_at: session
                        .latest_turn
                        .as_ref()
                        .and_then(|turn| turn.last_user_input_at),
                    priority: status_priority(session_row_status(session)),
                    waiting: false,
                })
                .collect::<Vec<_>>();
            keys = hold_working_places(&mut entries, &keys);
            outputs.push(json!({
                "ordered": order_sessions_by_activity(&entries)
                    .iter()
                    .map(|&index| entries[index].key)
                    .collect::<Vec<_>>(),
                "keys": keys.iter().collect::<BTreeMap<_, _>>(),
            }));
        }
        Ok(json!(outputs))
    })
}

pub(super) fn session_list_work_hold(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let mut holds = WorkHolds::new();
        let mut outputs = Vec::new();
        for step in input["steps"]
            .as_array()
            .ok_or("input.steps is not an array")?
        {
            let sessions = summaries(&step["sessions"])?;
            let running = typed(&step["agents"], "agents")?;
            let now = typed(&step["now"], "now")?;
            let mut entries = sessions
                .iter()
                .map(|session| WorkEntry {
                    key: &session.id,
                    work: RowAgentStatus {
                        status: session_row_status(session),
                        running,
                    },
                    over: is_work_over(session),
                })
                .collect::<Vec<_>>();
            holds = hold_work(&mut entries, &holds, now);
            outputs.push(json!({
                "shown": entries
                    .iter()
                    .map(|entry| json!({
                        "status": entry.work.status.as_str(),
                        "agents": entry.work.running,
                    }))
                    .collect::<Vec<_>>(),
                "deadline": work_hold_deadline(&holds),
            }));
        }
        Ok(json!(outputs))
    })
}

pub(super) fn session_list_flat_list_roots(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let rows = summaries(&input["rows"])?;
        let sessions = summaries(&input["sessions"])?;
        let rows: Vec<&HostSessionSummary> = rows.iter().collect();
        let tree: Vec<&HostSessionSummary> = sessions.iter().collect();
        let roots = flat_list_roots(&rows, &tree, |row| *row);
        Ok(json!(
            roots.iter().map(|row| row.id.as_str()).collect::<Vec<_>>()
        ))
    })
}

pub(super) fn paths_project_name(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(project_name(text_field(input, "cwd")?)))
    })
}

pub(super) fn paths_pretty_cwd(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(minicode_display::paths::pretty_cwd(text_field(
            input, "cwd"
        )?)))
    })
}

pub(super) fn appearance_folder_accent(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(
            match folder_accent(input["colorIndex"].as_i64(), input["customColor"].as_str()) {
                None => Value::Null,
                Some(Paint::Palette(palette)) => json!({ "palette": palette }),
                Some(Paint::Custom(hex)) => json!({ "custom": hex.as_str() }),
            },
        )
    })
}

pub(super) fn appearance_palette(cases: &Value) -> Result<(), String> {
    let cases = cases.as_array().ok_or("the vector file is not an array")?;
    if cases.len() != PROJECT_COLORS.len() {
        return Err(format!(
            "TS has {} project colours, the theme has {}",
            cases.len(),
            PROJECT_COLORS.len()
        ));
    }
    let problems: Vec<String> = cases
        .iter()
        .enumerate()
        .filter_map(|(index, case)| {
            let ts = case["output"].as_str().and_then(parse_css)?;
            let rust = channels(PROJECT_COLORS[index]);
            let within = (0..3).all(|i| (rust[i] - ts[i]).abs() <= BYTE_ROUNDED_TOLERANCE);
            (!within).then(|| {
                format!(
                    "project colour {index} {}: Rust gives {}, TS gives {}",
                    case["input"]["css"],
                    shown(rust),
                    shown(ts)
                )
            })
        })
        .collect();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

pub(super) fn appearance_project(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let fields = &input["fields"];
        let appearance = resolve_project_appearance(
            text_field(input, "cwd")?,
            ProjectFields {
                label: fields["label"].as_str(),
                mascot: fields["mascot"].as_str(),
                identity: serde_json::from_value(fields["identity"].clone()).ok(),
                icon: fields["icon"].as_str(),
                color_index: fields["colorIndex"].as_i64(),
                custom_color: fields["customColor"].as_str(),
            },
        );
        Ok(json!({
            "mascot": appearance.mascot.name,
            "rest": appearance.mascot.rest,
            "talk": appearance.mascot.talk,
            "color": match &appearance.color {
                Paint::Palette(index) => json!({ "palette": index }),
                Paint::Custom(hex) => {
                    if Rgb::parse(hex.as_str()) != Some(Rgb::hex(hex.packed())) {
                        return Err(format!("{} packs as {:06x}", hex.as_str(), hex.packed()));
                    }
                    json!({ "custom": hex.as_str() })
                }
            },
            "label": appearance.label,
        }))
    })
}

pub(super) fn appearance_session_mascot(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let attributes: minicode_protocol::sessions::Attributes =
            typed(&input["attributes"], "attributes")?;
        Ok(json!(session_mascot(&attributes)))
    })
}

pub(super) fn appearance_session_badges(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let attributes: minicode_protocol::sessions::Attributes = if input["attributes"].is_null() {
            BTreeMap::new()
        } else {
            typed(&input["attributes"], "attributes")?
        };
        let badges = session_badges(&attributes);
        Ok(json!({
            "shown": badges.shown.iter().map(|badge| json!({
                "key": badge.key,
                "text": badge.text,
            })).collect::<Vec<_>>(),
            "more": badges.more,
        }))
    })
}

pub(super) fn task_list_progress(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let items: Vec<minicode_protocol::sessions::TaskItem> =
            typed(&input["items"], "task items")?;
        Ok(json!(task_list_progress_label(&items)))
    })
}

pub(super) fn notes_title(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(note_title(text_field(input, "text")?)))
    })
}

pub(super) fn notes_unwrap_markdown(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(unwrap_markdown(text_field(input, "text")?)))
    })
}

pub(super) fn inbox_media_urls(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let key = minicode_app_client::rules::inbox_media::media_key(text_field(input, "url")?);
        Ok(json!({
            "key": key,
            "allowed": minicode_app_client::rules::inbox_media::is_inbox_media_url(key),
        }))
    })
}

pub(super) fn inbox_check_urls(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let url = input["url"].as_str();
        Ok(json!({
            "http": minicode_app_client::rules::inbox_checks::is_http_url(url),
            "job": minicode_app_client::rules::inbox_checks::actions_job_id(url, text_field(input, "repo")?),
        }))
    })
}

pub(super) fn notification_repository_urls(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(
            minicode_app_client::rules::notification_projects::inbox_project(
                text_field(input, "provider")?,
                text_field(input, "repo")?,
                text_field(input, "url")?,
                None,
            )
        ))
    })
}

pub(super) fn edit_last_turn_editable(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let session: minicode_protocol::sessions::Session = typed(&input["session"], "session")?;
        Ok(json!({
            "editable": can_edit_last_turn(&session),
            "block": last_user_turn_block(&session.blocks).map(|block| block.id.as_str()),
        }))
    })
}

pub(super) fn labels_handoff(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let from = text_field(input, "from")?
            .parse()
            .map_err(|error| format!("input.from: {error:?}"))?;
        let count = |field: &str| {
            input[field]
                .as_u64()
                .and_then(|count| u32::try_from(count).ok())
                .ok_or(format!("input.{field} is not a count"))
        };
        Ok(json!(handoff_label(
            &from,
            count("messages")?,
            count("omitted")?
        )))
    })
}

pub(super) fn labels_format_session_title(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let harness = text_field(input, "harness")?
            .parse()
            .map_err(|error| format!("input.harness: {error:?}"))?;
        Ok(json!(format_session_title(
            harness,
            text_field(input, "title")?
        )))
    })
}

pub(super) fn labels_session_id_line(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(session_id_line(
            text_field(input, "sessionId")?,
            text_field(input, "harness")?,
            input["harnessSessionId"].as_str()
        )))
    })
}

pub(super) fn labels_session_display_title(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let harness = text_field(input, "harness")?
            .parse()
            .map_err(|error| format!("input.harness: {error:?}"))?;
        Ok(json!(session_display_title(
            text_field(input, "title")?,
            &harness
        )))
    })
}
