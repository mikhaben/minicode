use minicode_app_client::rules::change_tree::{ChangeDir, change_sections};
use minicode_app_client::rules::git_rules::diff_comment::{DiffCommentTarget, format_diff_comment};
use minicode_app_client::rules::git_rules::graph::{
    CommitRef, GraphCommit, GraphNode, HistoryItem, LaneColor, NodeKind, NodeStyle, Swimlane,
    history_item_graph, layout_git_graph,
};
use minicode_app_client::rules::git_rules::pr_diff::{
    PrDiffMetaFile, merge_pr_diff, parse_pr_patch,
};
use minicode_app_client::rules::git_rules::text::{
    CommitPromptInput, PrPromptInput, build_commit_message_prompt, build_pr_content_prompt,
    format_commit_message, parse_commit_message, parse_pr_content, sanitize_commit_subject,
    sanitize_pr_title,
};
use minicode_app_client::rules::git_rules::working_tree::{
    DiffSide, prioritize_diff_files, prioritize_working_tree_diff_entries,
    working_tree_diff_entries, working_tree_diff_entry_label, working_tree_diff_focus_id,
};
use minicode_app_client::rules::unified_line::UnifiedLine;
use minicode_protocol::git::GitChangedFile;
use minicode_theme::{GIT_GRAPH_COLORS, Rgb};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::super::{pure_cases, text_field};

fn parsed<T: DeserializeOwned>(input: &Value, name: &str) -> Result<T, String> {
    serde_json::from_value(input[name].clone()).map_err(|error| format!("input.{name}: {error}"))
}

pub fn worktree_reservations(cases: &Value) -> Result<(), String> {
    use minicode_app_client::rules::worktree_reservations::{
        close_reserved_files, reserved_tab_open, reserved_worktree,
    };
    pure_cases(cases, |input| {
        let prev =
            parsed::<Vec<minicode_app_client::rules::workspace_tabs::WorkspaceTab>>(input, "prev")?;
        let next =
            parsed::<Vec<minicode_app_client::rules::workspace_tabs::WorkspaceTab>>(input, "next")?;
        let rows = parsed::<Vec<minicode_protocol::worktrees::WorktreeReservation>>(input, "rows")?;
        let keep = parsed::<Vec<String>>(input, "keep")?;
        Ok(
            json!({ "held": reserved_worktree(text_field(input, "path")?, &rows), "open": reserved_tab_open(&prev, &next, &rows), "closed": close_reserved_files(&next, &rows, |file| keep.contains(&file.id)) }),
        )
    })
}

fn optional_text<'a>(input: &'a Value, name: &str) -> Option<&'a str> {
    input[name].as_str()
}

fn tree_shape(dir: &ChangeDir) -> Value {
    json!({
        "name": dir.name,
        "path": dir.path,
        "status": dir.status,
        "dirs": dir.dirs.iter().map(tree_shape).collect::<Vec<_>>(),
        "files": dir.files.iter().map(|file| file.relative.as_str()).collect::<Vec<_>>(),
    })
}

pub fn change_tree(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let files: Vec<GitChangedFile> = parsed(input, "files")?;
        let sections = change_sections(&files);
        Ok(
            json!({ "staged": tree_shape(&sections.staged), "unstaged": tree_shape(&sections.unstaged) }),
        )
    })
}

fn hex(rgb: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b)
}

fn color(color: LaneColor) -> String {
    hex(match color {
        LaneColor::Lane(index) => GIT_GRAPH_COLORS.lanes[index],
        LaneColor::Current => GIT_GRAPH_COLORS.current,
        LaneColor::Upstream => GIT_GRAPH_COLORS.upstream,
    })
}

fn kind(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Head => "HEAD",
        NodeKind::Node => "node",
    }
}

fn lanes(lanes: &[Swimlane]) -> Vec<Value> {
    lanes
        .iter()
        .map(|lane| json!({ "id": lane.id, "color": color(lane.color) }))
        .collect()
}

fn item_shape(item: &HistoryItem) -> Value {
    let refs: Vec<Value> = item
        .refs
        .iter()
        .map(|graph_ref| {
            let mut shape = json!({ "name": graph_ref.name, "kind": graph_ref.kind });
            if let Some(ref_color) = graph_ref.color {
                shape["color"] = json!(color(ref_color));
            }
            shape
        })
        .collect();
    json!({
        "sha": item.sha,
        "parentIds": item.parent_ids,
        "kind": kind(item.kind),
        "inputSwimlanes": lanes(&item.input),
        "outputSwimlanes": lanes(&item.output),
        "refs": refs,
    })
}

fn node_shape(node: &GraphNode) -> Value {
    let mut shape =
        json!({ "cx": node.cx, "cy": node.cy, "r": node.r, "color": color(node.color) });
    match node.style {
        NodeStyle::Ring { stroke_width } => {
            shape["style"] = json!("ring");
            shape["strokeWidth"] = json!(stroke_width);
        }
        NodeStyle::Haloed { halo } => {
            shape["style"] = json!("haloed");
            shape["halo"] = json!(halo);
        }
        NodeStyle::Plain => shape["style"] = json!("plain"),
    }
    shape
}

fn graph_shape(item: &HistoryItem) -> Value {
    let graph = history_item_graph(item);
    json!({
        "width": graph.width,
        "height": graph.height,
        "paths": graph.paths.iter().map(|path| json!({ "d": path.d, "color": color(path.color), "strokeWidth": path.stroke_width })).collect::<Vec<_>>(),
        "node": node_shape(&graph.node),
    })
}

pub fn graph(cases: &Value) -> Result<(), String> {
    super::numeric_cases(cases, |input| {
        let commits: Vec<GraphCommit> = input["commits"]
            .as_array()
            .ok_or("input.commits is not an array")?
            .iter()
            .map(|commit| GraphCommit {
                sha: commit["sha"].as_str().unwrap_or_default().to_owned(),
                parents: commit["parents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                head: commit["head"].as_bool().unwrap_or(false),
                refs: commit["refs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|item| CommitRef {
                        name: item["name"].as_str().unwrap_or_default().to_owned(),
                        kind: item["kind"].as_str().unwrap_or_default().to_owned(),
                    })
                    .collect(),
            })
            .collect();
        Ok(json!(
            layout_git_graph(&commits)
                .iter()
                .map(|item| json!({ "item": item_shape(item), "graph": graph_shape(item) }))
                .collect::<Vec<_>>()
        ))
    })
}

pub fn pr_diff(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let files = parse_pr_patch(text_field(input, "patch")?);
        let files = match input.get("meta") {
            Some(_) => merge_pr_diff(&parsed::<Vec<PrDiffMetaFile>>(input, "meta")?, &files),
            None => files,
        };
        serde_json::to_value(files).map_err(|error| error.to_string())
    })
}

fn side(input: &Value, name: &str) -> Result<Option<DiffSide>, String> {
    match input.get(name) {
        None => Ok(None),
        Some(_) => parsed(input, name).map(Some),
    }
}

pub fn working_tree(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let files: Vec<GitChangedFile> = parsed(input, "files")?;
        let focus_path = optional_text(input, "focusPath");
        let focus_kind = side(input, "focusKind")?;
        let entries = working_tree_diff_entries(&files, side(input, "scope")?);
        Ok(json!({
            "entries": entries.iter().map(|entry| json!({ "id": entry.id, "kind": entry.kind, "label": working_tree_diff_entry_label(entry) })).collect::<Vec<_>>(),
            "focusId": working_tree_diff_focus_id(&entries, focus_path, focus_kind),
            "prioritized": prioritize_working_tree_diff_entries(&entries, focus_path, focus_kind).iter().map(|entry| entry.id.clone()).collect::<Vec<_>>(),
            "prioritizedFiles": prioritize_diff_files(&files, focus_path).iter().map(|file| file.relative.clone()).collect::<Vec<_>>(),
        }))
    })
}

pub fn text(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(raw) = optional_text(input, "commit") {
            return Ok(parse_commit_message(raw).map_or(Value::Null, |message| {
                json!({ "subject": message.subject, "body": message.body, "formatted": format_commit_message(&message) })
            }));
        }
        if let Some(raw) = optional_text(input, "pr") {
            return Ok(parse_pr_content(raw).map_or(
                Value::Null,
                |content| json!({ "title": content.title, "body": content.body }),
            ));
        }
        if let Some(raw) = optional_text(input, "subject") {
            return Ok(json!(sanitize_commit_subject(raw)));
        }
        if let Some(raw) = optional_text(input, "title") {
            return Ok(json!(sanitize_pr_title(raw)));
        }
        let commit = &input["commitPrompt"];
        if commit.is_object() {
            return Ok(json!(build_commit_message_prompt(&CommitPromptInput {
                branch: commit["branch"].as_str(),
                staged_summary: text_field(commit, "stagedSummary")?,
                staged_patch: text_field(commit, "stagedPatch")?,
            })));
        }
        let pr = &input["prPrompt"];
        Ok(json!(build_pr_content_prompt(&PrPromptInput {
            base_branch: text_field(pr, "baseBranch")?,
            head_branch: text_field(pr, "headBranch")?,
            commit_summary: text_field(pr, "commitSummary")?,
            diff_summary: text_field(pr, "diffSummary")?,
            diff_patch: text_field(pr, "diffPatch")?,
        })))
    })
}

pub fn diff_comment(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let line: UnifiedLine = parsed(input, "line")?;
        let target = DiffCommentTarget {
            path: text_field(input, "path")?,
            line: &line,
        };
        Ok(json!(format_diff_comment(
            &target,
            text_field(input, "comment")?
        )))
    })
}
