use minicode_app_client::rules::session_search::{
    SearchTitle, merge_message_matches, message_search_terms, normalize_session_search,
    rank_session_search,
};
use minicode_protocol::history::SessionSearchResult;
use serde_json::{Value, json};

use super::super::{pure_cases, typed};

pub fn normalize(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let text = input["text"].as_str().ok_or("input.text is not a string")?;
        Ok(json!(normalize_session_search(text)))
    })
}

pub fn rank(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let rows: Vec<(String, String)> = input["rows"]
            .as_array()
            .ok_or("input.rows is not an array")?
            .iter()
            .map(|row| {
                (
                    row["id"].as_str().unwrap_or_default().to_owned(),
                    row["title"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let titles: Vec<SearchTitle> = rows
            .iter()
            .map(|(_, title)| SearchTitle::new(title))
            .collect();
        let messages: Vec<String> = typed(&input["messages"], "messages")?;
        let query = input["query"]
            .as_str()
            .ok_or("input.query is not a string")?;
        let ranked = rank_session_search(&rows, &titles, query, |(id, _)| messages.contains(id));
        Ok(json!(ranked.iter().map(|(id, _)| id).collect::<Vec<_>>()))
    })
}

pub fn message_matches(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let query = input["query"]
            .as_str()
            .ok_or("input.query is not a string")?;
        let given: Vec<(String, SessionSearchResult)> = typed(&input["results"], "results")?;
        let terms = message_search_terms(query);
        let asked: Vec<&str> = terms.iter().map(|(_, raw)| raw.as_str()).collect();
        let results: Vec<SessionSearchResult> = terms
            .iter()
            .map(|(_, raw)| {
                given
                    .iter()
                    .find(|(word, _)| word == raw)
                    .map(|(_, result)| result.clone())
                    .unwrap_or_default()
            })
            .collect();
        let merged = merge_message_matches(&terms, &results);
        Ok(json!({
            "asked": asked,
            "hits": merged.hits.iter().map(|hit| json!([hit.session_id, hit.block_id])).collect::<Vec<_>>(),
            "truncated": merged.truncated,
        }))
    })
}
