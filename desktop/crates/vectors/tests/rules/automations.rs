use super::super::basics::whole_field;
use super::super::catalog::{clock_format, zoned};
use super::super::pure_cases;
use super::super::runtime::typed;
use minicode_app_client::rules::automation_mentions::{MentionPart, automation_mention_parts};
use minicode_app_client::rules::automation_status::{
    Now, StatusFacts, automation_status_look, run_place,
};
use minicode_app_client::rules::time::{clock_times_in, format_next_run};
use serde_json::{Value, json};

pub fn next_run(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let (at, now) = (whole_field(input, "at")?, whole_field(input, "now")?);
        Ok(json!(format_next_run(
            at,
            now,
            clock_format(input)?,
            &tz,
            &text
        )))
    })
}

pub fn status_look(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let facts = &input["facts"];
        let optional = |name: &str| facts.get(name).filter(|value| !value.is_null());
        let look = automation_status_look(
            &StatusFacts {
                status: typed(&facts["status"], "automation status")?,
                pause_cause: optional("pauseCause")
                    .map(|cause| typed(cause, "pause cause"))
                    .transpose()?,
                target_title: optional("targetTitle").and_then(Value::as_str),
                undelivered: facts["undelivered"].as_bool().ok_or("facts.undelivered")?,
                next_run_at: optional("nextRunAt").and_then(Value::as_i64),
                event: optional("event").and_then(Value::as_str),
            },
            &Now {
                at_ms: whole_field(input, "now")?,
                clock: clock_format(input)?,
                tz: &tz,
                text: &text,
            },
        );
        Ok(json!({
            "row": look.row.id(),
            "pause": look.pause.map(|tone| tone.as_str()),
            "line": look.line,
            "tone": look.tone.as_str(),
            "broken": look.broken,
        }))
    })
}

pub fn mention_parts(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let text = input["text"].as_str().ok_or("input.text")?;
        Ok(Value::Array(
            automation_mention_parts(text)
                .into_iter()
                .map(|part| match part {
                    MentionPart::Text(text) => json!({ "text": text }),
                    MentionPart::Automation(mention) => {
                        json!({ "automation": { "id": mention.id, "name": mention.name } })
                    }
                })
                .collect(),
        ))
    })
}

pub fn clock_times(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let (_, text) = zoned(input)?;
        let reason = input["text"].as_str().ok_or("input.text")?;
        Ok(json!(clock_times_in(reason, clock_format(input)?, &text)))
    })
}

pub fn run_places(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let place = run_place(&typed(&input["run"], "automation run")?);
        Ok(json!({
            "title": place.title,
            "reason": place.reason,
            "hint": place.hint,
            "opens": place.opens.map(|opens| json!({
                "sessionId": opens.session_id,
                "messageId": opens.message_id,
            })),
        }))
    })
}
