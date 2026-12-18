use minicode_app_client::rules::file_names::{
    NameIssueKind, dirs_touched_by_create, dirs_touched_by_move, format_editor_selection_reference,
    inline_file_name, leaf_name, path_segments, resolve_workspace_file_reference,
    validate_file_name, well_formed_file_name, workspace_file_href,
};
use minicode_app_client::rules::file_preview::{is_image_path, sniff_image_mime};
use minicode_app_client::rules::file_ranking::{MAX_RESULTS, rank_project_files};
use minicode_app_client::rules::line_endings::{
    LineEnding, detect_line_ending, normalize_line_breaks, restore_line_ending,
};
use minicode_display::mentions::ProjectFile;
use serde_json::{Value, json};

use super::super::{pure_cases, text_field, typed};

pub fn validate_name(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let siblings: Vec<String> = typed(&input["siblings"], "list of sibling names")?;
        Ok(
            match validate_file_name(text_field(input, "raw")?, &siblings) {
                None => Value::Null,
                Some(issue) => {
                    let mut out =
                        serde_json::to_value(&issue).map_err(|error| error.to_string())?;
                    if !matches!(issue.kind, NameIssueKind::Exists | NameIssueKind::Invalid)
                        && let Some(object) = out.as_object_mut()
                    {
                        object.remove("name");
                    }
                    out
                }
            },
        )
    })
}

pub fn segments(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let raw = text_field(input, "raw")?;
        Ok(
            json!({ "wellFormed": well_formed_file_name(raw), "segments": path_segments(raw), "leaf": leaf_name(raw) }),
        )
    })
}

pub fn dirs_touched(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(match input.get("create") {
            Some(create) =>
                dirs_touched_by_create(text_field(create, "parent")?, text_field(create, "name")?),
            None => dirs_touched_by_move(
                text_field(&input["move"], "from")?,
                text_field(&input["move"], "to")?
            ),
        }))
    })
}

pub fn rank(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let files = input["files"]
            .as_array()
            .ok_or("input.files is not a list")?
            .iter()
            .map(|file| {
                Ok(ProjectFile {
                    name: text_field(file, "name")?.to_owned(),
                    path: text_field(file, "path")?.to_owned(),
                    relative: text_field(file, "relative")?.to_owned(),
                    is_dir: false,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let recents: Vec<String> = typed(&input["recents"], "list of recent paths")?;
        let limit = input["limit"]
            .as_u64()
            .and_then(|limit| usize::try_from(limit).ok())
            .unwrap_or(MAX_RESULTS);
        Ok(json!(
            rank_project_files(&files, text_field(input, "query")?, &recents, limit)
                .into_iter()
                .map(|ranked| json!({ "path": ranked.file.path, "score": ranked.score, "positions": ranked.positions }))
                .collect::<Vec<_>>()
        ))
    })
}

pub fn markdown_links(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(inline) = input["inline"].as_str() {
            return Ok(json!(inline_file_name(inline)));
        }
        let link = &input["link"];
        let url = text_field(link, "url")?;
        let reference =
            resolve_workspace_file_reference(url, link["cwd"].as_str(), link["home"].as_str());
        Ok(json!(reference.map_or_else(
            || url.to_owned(),
            |reference| workspace_file_href(&reference)
        )))
    })
}

fn line_ending(text: &str) -> Result<LineEnding, String> {
    match text {
        "\n" => Ok(LineEnding::Lf),
        "\r\n" => Ok(LineEnding::CrLf),
        "\r" => Ok(LineEnding::Cr),
        other => Err(format!("unknown line ending {other:?}")),
    }
}

pub fn line_endings(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(restore) = input.get("restore") {
            return Ok(json!(restore_line_ending(
                text_field(restore, "text")?,
                line_ending(text_field(restore, "eol")?)?
            )));
        }
        let text = text_field(input, "text")?;
        Ok(
            json!({ "normalized": normalize_line_breaks(text), "ending": detect_line_ending(text).as_str() }),
        )
    })
}

pub fn selection_reference(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let line = |name: &str| {
            input[name]
                .as_u64()
                .and_then(|line| u32::try_from(line).ok())
                .ok_or(format!("input.{name} is not a line"))
        };
        Ok(json!(format_editor_selection_reference(
            text_field(input, "path")?,
            line("startLine")?,
            line("endLine")?
        )))
    })
}

pub fn image_path(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(is_image_path(text_field(input, "path")?)))
    })
}

pub fn document_image_path(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        Ok(json!(
            minicode_app_client::rules::file_preview::resolve_document_image(
                text_field(input, "src")?,
                text_field(input, "documentPath")?,
                text_field(input, "root")?
            )
        ))
    })
}

pub fn editor_literal_search(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let text = text_field(input, "text")?;
        let (matches, _) = minicode_app_client::rules::editor_search::literal_matches(
            text,
            text_field(input, "search")?,
            !input["caseSensitive"].as_bool().unwrap_or(false),
            None,
            |_| true,
        );
        Ok(json!(matches.iter().map(|matched| json!({ "from": text[..matched.range.start].encode_utf16().count(), "to": text[..matched.range.end].encode_utf16().count(), "precise": matched.precise })).collect::<Vec<_>>()))
    })
}

pub fn regex_replacement(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let captures = input["captures"]
            .as_array()
            .ok_or("expected captures")?
            .iter()
            .map(Value::as_str)
            .collect::<Vec<_>>();
        Ok(json!(
            minicode_app_client::rules::editor_search::expand_regex_replacement(
                text_field(input, "template")?,
                &captures
            )
        ))
    })
}

pub fn markdown_source(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let text = text_field(input, "text")?;
        Ok(
            json!({ "headings": minicode_app_client::rules::markdown_source::heading_ranges(text).iter().map(|range| json!({ "start": range.start, "end": range.end })).collect::<Vec<_>>(), "lines": minicode_app_client::rules::markdown_source::line_count(text) }),
        )
    })
}

pub fn cwd_resource(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let mut state = minicode_app_client::rules::cwd_resource::ReadState::default();
        let mut active = None;
        let mut calls = 0;
        let mut snapshot = json!({ "settled": false });
        let mut output = Vec::new();
        for step in input.as_array().ok_or("expected read steps")? {
            if let Some(read) = step["read"].as_bool()
                && let Some(epoch) = state.begin(read)
            {
                active = Some(epoch);
                calls += 1;
            }
            if let Some(value) = step.get("seed") {
                state.seed();
                snapshot = json!({ "data": value, "settled": true });
            }
            if step.get("finish").is_some() || step.get("error").is_some() {
                let (accept, pending) = state.complete(active.take().ok_or("no active read")?);
                if accept {
                    snapshot["settled"] = json!(true);
                    if let Some(value) = step.get("finish") {
                        snapshot = json!({ "data": value, "settled": true });
                    } else {
                        snapshot["error"] = step["error"].clone();
                    }
                }
                if pending {
                    active = state.begin(false);
                    calls += 1;
                }
            }
            output.push(json!({ "calls": calls, "snapshot": snapshot.clone() }));
        }
        Ok(json!(output))
    })
}

pub fn document_image_mime(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let hex = text_field(input, "hex")?;
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).map_err(|error| error.to_string()))
            .collect::<Result<Vec<u8>, String>>()?;
        Ok(json!(
            minicode_app_client::rules::file_preview::sniff_document_image_mime(
                text_field(input, "path")?,
                &bytes
            )
        ))
    })
}

pub fn sniff_image(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let hex = text_field(input, "hex")?;
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).map_err(|error| error.to_string()))
            .collect::<Result<Vec<u8>, String>>()?;
        Ok(json!(sniff_image_mime(&bytes)))
    })
}
