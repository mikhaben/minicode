use super::*;

pub(crate) fn conclusion_state(value: &str) -> CheckState {
    match value.trim().to_uppercase().as_str() {
        "SUCCESS" => CheckState::Pass,
        "FAILURE" | "ERROR" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE" => {
            CheckState::Fail
        }
        "QUEUED" | "IN_PROGRESS" | "PENDING" | "WAITING" | "REQUESTED" => CheckState::Pending,
        "NEUTRAL" | "SKIPPED" => CheckState::Skipping,
        "CANCELLED" => CheckState::Cancel,
        _ => CheckState::Unknown,
    }
}

pub(crate) fn check_state(status: &str, conclusion: &str) -> CheckState {
    match status.trim().to_uppercase().as_str() {
        "QUEUED" | "IN_PROGRESS" | "PENDING" | "WAITING" | "REQUESTED" => CheckState::Pending,
        "" | "COMPLETED" => conclusion_state(conclusion),
        _ => CheckState::Unknown,
    }
}

pub(super) fn string_at(value: &Value, path: &[&str]) -> Option<String> {
    at(value, path).and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn parse_checks(value: &Value) -> Result<GithubChecks, BackendError> {
    let head_oid = text(value, &["headRefOid"]);
    if head_oid.is_empty() {
        return Err(invalid("Pull request is missing head commit"));
    }
    let rollup = match at(value, &["statusCheckRollup"]) {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(rows)) => rows.as_slice(),
        Some(_) => return Err(invalid("GitHub returned invalid checks")),
    };
    let mut checks = Vec::with_capacity(rollup.len());
    for node in rollup {
        if !node.is_object() {
            return Err(invalid("GitHub returned invalid checks"));
        }
        let typename = text(node, &["__typename"]);
        let status = if typename.is_empty() {
            !text(node, &["context"]).is_empty()
        } else {
            typename.to_lowercase() == "statuscontext"
        };
        let url = text(node, &[if status { "targetUrl" } else { "detailsUrl" }]);
        checks.push(GithubCheck {
            name: text(node, &[if status { "context" } else { "name" }]),
            workflow: if status {
                String::new()
            } else {
                text(node, &["workflowName"])
            },
            state: if status {
                conclusion_state(&text(node, &["state"]))
            } else {
                check_state(&text(node, &["status"]), &text(node, &["conclusion"]))
            },
            url: (!url.is_empty()).then_some(url),
            started_at: string_at(node, &[if status { "createdAt" } else { "startedAt" }]),
            completed_at: if status {
                None
            } else {
                string_at(node, &["completedAt"])
            },
        });
    }
    Ok(GithubChecks { head_oid, checks })
}

pub(crate) fn parse_diff_meta(value: &Value) -> InboxDiff {
    InboxDiff {
        additions: number(value, &["additions"]),
        deletions: number(value, &["deletions"]),
        files: array(value, &["files"])
            .iter()
            .map(|row| DiffFile {
                path: text(row, &["path"]),
                additions: number(row, &["additions"]),
                deletions: number(row, &["deletions"]),
            })
            .collect(),
        patch: String::new(),
        truncated: false,
    }
}

pub(crate) fn parse_oids(value: &Value) -> Result<(String, String), BackendError> {
    let base = text(value, &["baseRefOid"]);
    let head = text(value, &["headRefOid"]);
    let hex = |oid: &str| !oid.is_empty() && oid.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !hex(&base) || !hex(&head) {
        return Err(invalid("Pull request is missing base or head commit"));
    }
    Ok((base, head))
}

pub(crate) fn check_details_prefix(repo: &str, job_id: &str) -> Result<String, BackendError> {
    let refused = || bad_input("Invalid GitHub repository or job ID");
    let repo = repo_name(repo)?;
    let part = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    };
    let job = job_id.as_bytes();
    let job_ok = !job.is_empty() && job[0] != b'0' && job.iter().all(u8::is_ascii_digit);
    if !repo.split('/').all(part) || !job_ok {
        return Err(refused());
    }
    Ok(format!("repos/{repo}"))
}

pub(crate) fn parse_job(job: &Value, job_id: &str) -> Result<GithubCheckDetails, BackendError> {
    if number(job, &["id"]).to_string() != job_id {
        return Err(invalid("GitHub returned a different job"));
    }
    Ok(GithubCheckDetails {
        steps: array(job, &["steps"])
            .iter()
            .map(|row| GithubCheckStep {
                name: text(row, &["name"]),
                state: check_state(&text(row, &["status"]), &text(row, &["conclusion"])),
                started_at: string_at(row, &["started_at"]),
                completed_at: string_at(row, &["completed_at"]),
            })
            .collect(),
        annotations: Vec::new(),
        notice: None,
    })
}

pub(crate) fn check_run_id(job: &Value, prefix: &str) -> Option<String> {
    let url = text(job, &["check_run_url"]);
    let base = format!("https://api.github.com/{prefix}/check-runs/");
    let id = url.replacen(&base, "", 1);
    (!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())).then_some(id)
}

pub(crate) fn add_annotations(details: &mut GithubCheckDetails, annotations: Option<&Value>) {
    match annotations {
        Some(Value::Array(rows)) => {
            details.annotations = rows
                .iter()
                .map(|row| GithubAnnotation {
                    path: text(row, &["path"]),
                    line: number(row, &["start_line"]),
                    message: text(row, &["message"]),
                    level: text(row, &["annotation_level"]),
                })
                .collect();
            if rows.len() == ANNOTATIONS_PAGE {
                details.notice = Some(
                    "Showing the first 100 annotations. View the full log on GitHub for more."
                        .to_owned(),
                );
            }
        }
        Some(_) => {
            details.notice =
                Some("Could not load error annotations. View the full log on GitHub.".to_owned());
        }
        None => {
            details.notice =
                Some("Error annotations are unavailable. View the full log on GitHub.".to_owned());
        }
    }
}
