use super::super::pure_cases;
use minicode_app_client::rules::catalog::{
    PickerKind, PickerSkill, SKILL_PICKER_LIMIT, commands_as_skills, rank_skills,
};
use minicode_app_client::rules::skills::{Token, replace_slash_token};
use minicode_protocol::context::Command;
use serde_json::{Value, json};

pub fn collation(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let locale = text(input, "locale")?;
        let mut names: Vec<String> =
            serde_json::from_value(input["names"].clone()).map_err(|error| error.to_string())?;
        let mut failure = None;
        names.sort_by(|a, b| {
            minicode_app_client::rules::collation::compare_in(locale, a, b).unwrap_or_else(
                |error| {
                    failure = Some(error);
                    std::cmp::Ordering::Equal
                },
            )
        });
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(json!(names))
    })
}

fn text<'a>(input: &'a Value, name: &str) -> Result<&'a str, String> {
    input[name]
        .as_str()
        .ok_or_else(|| format!("input.{name} is not a string"))
}

fn units(input: &Value, name: &str) -> Result<usize, String> {
    input[name]
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| format!("{name} is not a whole number"))
}

pub fn rank(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let app = input["app"]
            .as_array()
            .ok_or("input.app is not an array")?
            .iter()
            .map(|command| {
                Ok(PickerSkill {
                    name: text(command, "name")?.to_owned(),
                    description: text(command, "description")?.to_owned(),
                    invocation: text(command, "invocation")?.to_owned(),
                    kind: PickerKind::App,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let commands: Vec<Command> = serde_json::from_value(input["commands"].clone())
            .map_err(|error| format!("not a command list: {error}"))?;
        let skills: Vec<PickerSkill> = app
            .into_iter()
            .chain(commands_as_skills(&commands))
            .collect();
        let limit = match &input["limit"] {
            Value::Null => SKILL_PICKER_LIMIT,
            _ => units(input, "limit")?,
        };
        let ranked = rank_skills(&skills, text(input, "query")?, limit);
        Ok(json!(
            ranked
                .iter()
                .map(|skill| skill.invocation.as_str())
                .collect::<Vec<_>>()
        ))
    })
}

pub fn replace_slash(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let token = &input["token"];
        let token = Token {
            start: units(token, "start")?,
            end: units(token, "end")?,
            query: text(token, "query")?.to_owned(),
        };
        Ok(json!(replace_slash_token(
            text(input, "text")?,
            &token,
            text(input, "name")?
        )))
    })
}
