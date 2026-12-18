use super::super::pure_cases;
use minicode_app_client::rules::skill_document::{
    parse_frontmatter, skill_document, unread_header_markdown,
};
use serde_json::{Value, json};

pub fn frontmatter(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(parse_frontmatter(
            input["source"].as_str().ok_or("source must be a string")?
        )))
    })
}
pub fn document(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(skill_document(
            input["text"].as_str().ok_or("text must be a string")?
        )))
    })
}
pub fn unread_header(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(unread_header_markdown(
            input["source"].as_str().ok_or("source must be a string")?,
            input["body"].as_str().ok_or("body must be a string")?
        )))
    })
}
