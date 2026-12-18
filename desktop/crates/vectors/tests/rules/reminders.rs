use super::super::pure_cases;
use serde_json::{Value, json};
pub fn time(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let tz = jiff::tz::TimeZone::get(input["timezone"].as_str().ok_or("timezone")?)
            .map_err(|error| error.to_string())?;
        Ok(json!(minicode_app_client::rules::reminders::reminder_time(
            input["preset"].as_str().ok_or("preset")?,
            input["now"].as_i64().ok_or("now")?,
            &tz
        )))
    })
}
