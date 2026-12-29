use super::attributes::{AttributePatch, app_namespace};
use super::command::{SESSION_TITLE_CHARS, at_most, chars, id};
use super::core::SessionCoreHandle;
use super::core::lifecycle::Change;
use super::core::lifecycle::Receipt;
use super::errors::SessionError;
use super::ports::LinkedItemCheck;
use minicode_kernel::CommandId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::sessions::{
    LinkedWorkItem, SessionMarkSeenParams, SessionMarkSeenResult, SessionUpdateParams,
    SessionUpdateResult, SessionsUpdate, WorkItemKind,
};
use minicode_protocol::settings::FallbackModel;
use minicode_protocol::{AppId, Method};
use minicode_runtime::Admitted;
use minicode_runtime::receipts::signature;
use serde_json::json;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionPatch {
    pub title: Option<String>,
    pub archived: Option<bool>,
    pub linked_work_item: Option<Option<LinkedWorkItem>>,
    pub fallback_models: Option<Option<Vec<FallbackModel>>>,
    pub automation_id: Option<String>,
    pub seen_at: Option<i64>,
}

impl SessionPatch {
    pub fn of(params: &SessionUpdateParams) -> SessionPatch {
        SessionPatch {
            title: params.title.clone(),
            archived: params.archived,
            linked_work_item: params.linked_work_item.clone(),
            fallback_models: params.fallback_models.clone(),
            automation_id: None,
            seen_at: None,
        }
    }

    pub(crate) fn check(&self, linked: &dyn LinkedItemCheck) -> Result<(), SessionError> {
        if *self == SessionPatch::default() {
            return Err(SessionError::EmptyUpdate);
        }
        if let Some(title) = &self.title {
            if title.trim().is_empty() {
                return Err(SessionError::BlankTitle);
            }
            at_most(
                "The session title is too long.",
                "session_title_chars",
                SESSION_TITLE_CHARS,
                chars(title),
            )?;
        }
        if let Some(Some(item)) = &self.linked_work_item {
            check_linked_work_item(item, linked)?;
        }
        if let Some(Some(models)) = &self.fallback_models {
            super::fallback::check_models(models)?;
        }
        Ok(())
    }
}

pub(crate) fn check_linked_work_item(
    item: &LinkedWorkItem,
    linked: &dyn LinkedItemCheck,
) -> Result<(), SessionError> {
    if linked.parse(&item.url).as_ref() != Some(item) {
        return Err(SessionError::WorkItemMismatch {
            kind: match item.kind {
                WorkItemKind::Pr => "pull request",
                _ => "issue",
            },
            url: item.url.clone(),
        });
    }
    Ok(())
}

pub(crate) async fn admit(
    core: &SessionCoreHandle,
    owner: AppId,
    command_id: CommandId,
    mut params: SessionUpdateParams,
) -> Result<Admitted<SessionUpdateResult>, BackendError> {
    params.app = Some(owner);
    id(&params.project_id, "project id", "project_id_chars")?;
    id(&params.session_id, "session id", "session_id_chars")?;
    let patch = SessionPatch::of(&params);
    if params.attributes.is_empty() || patch != SessionPatch::default() {
        patch.check(core.linked())?;
    }
    let attributes = (!params.attributes.is_empty()).then(|| AttributePatch {
        namespace: app_namespace(owner),
        changes: params.attributes.clone(),
    });
    if let Some(attributes) = &attributes {
        attributes.check_keys()?;
    }
    let receipt = Receipt {
        command_id,
        signature: signature(
            SessionsUpdate::NAME,
            &json!({ "params": params, "writer": app_namespace(owner) }),
        ),
    };
    let change = Change {
        patch,
        user_unarchive: params.archived == Some(false),
        attributes,
        expected_revision: params.expected_revision,
        unless_kept: false,
        unless_held: false,
        stop_request: None,
    };
    if params.archived == Some(true) && params.stop_working == Some(true) {
        let summary = core
            .stop_and_archive(
                owner,
                &params.session_id,
                &params.project_id,
                change,
                receipt,
            )
            .await?;
        return Ok(Admitted::Done(summary));
    }
    let summary = core
        .update(
            Some(owner),
            &params.session_id,
            Some(&params.project_id),
            change,
            Some(receipt),
            None,
        )
        .await?;
    Ok(Admitted::Done(summary))
}

pub(crate) async fn mark_seen(
    core: &SessionCoreHandle,
    owner: AppId,
    params: SessionMarkSeenParams,
) -> Result<SessionMarkSeenResult, BackendError> {
    id(&params.project_id, "project id", "project_id_chars")?;
    id(&params.session_id, "session id", "session_id_chars")?;
    let summary = core
        .mark_seen(owner, &params.session_id, &params.project_id)
        .await?;
    let seen_at = summary.seen_at.ok_or_else(|| {
        BackendError::new(
            ErrorCode::Internal,
            format!(
                "session {} has no seen time right after it was marked",
                params.session_id
            ),
        )
    })?;
    Ok(SessionMarkSeenResult { seen_at })
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_kernel::error::{BackendError, ErrorCode};

    fn item(kind: WorkItemKind, repo: &str, number: u64) -> LinkedWorkItem {
        let path = if kind == WorkItemKind::Pr {
            "pull"
        } else {
            "issues"
        };
        LinkedWorkItem {
            kind,
            repo: repo.to_owned(),
            number,
            url: format!("https://github.com/{repo}/{path}/{number}"),
        }
    }

    struct Canonical;

    impl LinkedItemCheck for Canonical {
        fn parse(&self, url: &str) -> Option<LinkedWorkItem> {
            let path = url.strip_prefix("https://github.com/")?;
            let (repo, rest) = path.rsplit_once('/').and_then(|(head, number)| {
                let (repo, word) = head.rsplit_once('/')?;
                Some((repo, (word, number)))
            })?;
            let kind = match rest.0 {
                "pull" => WorkItemKind::Pr,
                "issues" => WorkItemKind::Issue,
                _ => return None,
            };
            Some(item(kind, repo, rest.1.parse().ok()?))
        }
    }

    fn refused(patch: SessionPatch) -> BackendError {
        BackendError::from(patch.check(&Canonical).expect_err("the patch was taken"))
    }

    #[test]
    fn a_patch_changes_something_valid() {
        assert_eq!(refused(SessionPatch::default()).code, ErrorCode::BadRequest);
        let title = |title: &str| SessionPatch {
            title: Some(title.to_owned()),
            ..SessionPatch::default()
        };
        assert_eq!(refused(title("  \n")).code, ErrorCode::BadRequest);
        let long = refused(title(&"é".repeat(201)));
        assert_eq!(long.code, ErrorCode::LimitExceeded);
        assert!(
            long.message
                .ends_with("session_title_chars=200, asked for 201"),
            "{}",
            long.message
        );
        title(&"é".repeat(200)).check(&Canonical).unwrap();

        let link = |item: LinkedWorkItem| SessionPatch {
            linked_work_item: Some(Some(item)),
            ..SessionPatch::default()
        };
        let issue = item(WorkItemKind::Issue, "fixture/repo", 1);
        link(issue.clone()).check(&Canonical).unwrap();
        for wrong in [
            LinkedWorkItem {
                number: 2,
                ..issue.clone()
            },
            LinkedWorkItem {
                kind: WorkItemKind::Pr,
                ..issue.clone()
            },
            LinkedWorkItem {
                repo: "fixture/other".to_owned(),
                ..issue.clone()
            },
            LinkedWorkItem {
                url: "https://github.com/fixture/repo/issues/1/".to_owned(),
                ..issue.clone()
            },
        ] {
            assert_eq!(refused(link(wrong)).code, ErrorCode::BadRequest);
        }
        let clear = SessionPatch {
            linked_work_item: Some(None),
            ..SessionPatch::default()
        };
        clear.check(&Canonical).unwrap();
        let automation = SessionPatch {
            automation_id: Some("nightly".to_owned()),
            ..SessionPatch::default()
        };
        automation.check(&Canonical).unwrap();
    }
}
