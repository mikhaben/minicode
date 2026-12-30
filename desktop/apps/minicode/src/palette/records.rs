use std::collections::HashSet;

use minicode_app_client::rules::app_search::{AppSearchHit, RecordHit};
use minicode_app_client::rules::paths::project_name;
use minicode_connection::minicode_protocol::context::{Note, NoteScope};
use minicode_connection::minicode_protocol::jobs::{
    Job, JobRole, JobStatus, JobsActiveState, RemoteMachineJobsStatus,
};
use minicode_ui::icon::HugeIcon;
use minicode_ui::palette::PaletteIcon;

use crate::jobs::state::{classify_job, is_job_machine_offline, job_machine};
use crate::scope::Scope;

use super::index::SessionTitleIndex;
use super::{Picked, Row};

pub(super) struct SearchJobs {
    pub(super) rows: Vec<Job>,
    pub(super) machines: Vec<RemoteMachineJobsStatus>,
}

impl SearchJobs {
    pub(super) fn from_sources(active: Option<JobsActiveState>, history: Vec<Job>) -> Self {
        let active_available = active.is_some();
        let history = history
            .into_iter()
            .filter(|job| !active_available || job.status == JobStatus::Ended);
        let (live, machines) = match active {
            Some(active) => (
                active
                    .running
                    .into_iter()
                    .chain(active.queued)
                    .chain(active.recent)
                    .collect(),
                active.remote_machines,
            ),
            None => (Vec::new(), Vec::new()),
        };
        let mut seen = HashSet::new();
        let rows = live
            .into_iter()
            .chain(history)
            .filter(|job| seen.insert(job.id.clone()))
            .collect();
        Self { rows, machines }
    }
}

fn record_score<'a>(
    query: &str,
    title: &str,
    fields: impl IntoIterator<Item = &'a str>,
) -> Option<i64> {
    let title = title.to_lowercase();
    if title == query {
        return Some(2);
    }
    let mut unmatched: Vec<&str> = query
        .split_whitespace()
        .filter(|term| !title.contains(*term))
        .collect();
    if unmatched.is_empty() {
        return Some(1);
    }
    for field in fields {
        let lower = field.to_lowercase();
        unmatched.retain(|term| !lower.contains(*term));
        if unmatched.is_empty() {
            return Some(0);
        }
    }
    None
}

pub(super) fn rank_note(note: &Note, query: &str) -> Option<(AppSearchHit, Row)> {
    let source = note
        .source_cwd
        .as_deref()
        .filter(|cwd| minicode_display::paths::looks_like_project(cwd));
    let project = source.map(project_name);
    let project_id = match note.scope.as_ref() {
        Some(NoteScope::Project { project_id }) => Some(project_id.as_str()),
        _ => None,
    };
    let score = record_score(
        query,
        &note.title,
        [
            Some(note.slug.as_str()),
            source,
            project_id,
            Some(note.body.as_str()),
        ]
        .into_iter()
        .flatten(),
    )?;
    Some((
        AppSearchHit::Note(RecordHit {
            id: format!("note:{}", note.id),
            score,
            updated_at: note.updated_at,
        }),
        Row {
            label: note.title.clone(),
            detail: project.map_or_else(
                || note.slug.clone(),
                |name| format!("{name} · {}", note.slug),
            ),
            target: Picked::Note(note.id.clone()),
            icon: PaletteIcon::Glyph(HugeIcon::File.into()),
        },
    ))
}

pub(super) fn rank_job(
    job: &Job,
    machines: &[RemoteMachineJobsStatus],
    local_name: &str,
    sessions: &SessionTitleIndex,
    query: &str,
) -> Option<(AppSearchHit, Row)> {
    let machine = match job_machine(job) {
        Some(env) => machines
            .iter()
            .find(|machine| machine.environment_id == env)
            .map(|machine| machine.name.as_str())
            .or(job.machine_name.as_deref())
            .unwrap_or(env),
        None if job.role == JobRole::Origin => job.machine_name.as_deref().unwrap_or(local_name),
        None => local_name,
    };
    let session_title = job.session_id.as_deref().and_then(|id| {
        if job.role == JobRole::Runner
            && let Some(env) = &job.origin_env
        {
            let scope = Scope {
                env: Some(env.clone()),
            };
            sessions.display_title(&scope.id(id))
        } else {
            sessions.display_title(id)
        }
    });
    let status = classify_job(job, is_job_machine_offline(job, machines, &[])).label();
    let score = record_score(
        query,
        &job.title,
        [
            Some(job.id.as_str()),
            Some(machine),
            Some(status.as_str()),
            Some(job.status.as_str()),
            Some(job.cwd.as_str()),
            job.rel_dir.as_deref(),
            job.project_id.as_deref(),
            session_title,
            job.session_id.as_deref(),
            job.commit_sha.as_deref(),
            job.machine_id.as_deref(),
            job.origin_env.as_deref(),
        ]
        .into_iter()
        .flatten()
        .chain(job.locks.iter().map(String::as_str)),
    )?;
    Some((
        AppSearchHit::Job(RecordHit {
            id: format!("job:{}", job.id),
            score,
            updated_at: job.updated_at,
        }),
        Row {
            label: job.title.clone(),
            detail: match session_title {
                Some(title) => format!("{machine} · {status} · {title}"),
                None => format!("{machine} · {status}"),
            },
            target: Picked::Job(job.id.clone()),
            icon: PaletteIcon::Glyph(HugeIcon::Terminal.into()),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_result_can_match_title_body_slug_or_project() {
        let note = Note {
            id: "fixture".into(),
            title: "Design review".into(),
            body: "Document the amber border.".into(),
            slug: "launch-decisions".into(),
            source_cwd: Some("/synthetic/blueprints".into()),
            source_session_id: None,
            source_block_id: None,
            scope: None,
            created_at: 1,
            updated_at: 2,
        };
        for term in [
            "design review",
            "amber border",
            "launch-decisions",
            "blueprints",
        ] {
            let (_, row) = rank_note(&note, term).unwrap_or_else(|| panic!("note matches {term}"));
            assert_eq!(row.target, Picked::Note("fixture".into()));
        }
        assert!(rank_note(&note, "green border").is_none());
    }
}
