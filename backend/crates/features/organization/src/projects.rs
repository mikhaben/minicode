use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use tokio::sync::watch;

use super::error::OrganizationError;
use super::logos::ProjectLogos;
use super::read;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::Store;
use minicode_protocol::AppId;
use minicode_protocol::sessions::{HostProject, ProjectIdentity, ProjectUpdateParams};
use minicode_runtime::TopicItem;
use minicode_sessions::is_mascot_id;

pub(crate) const NEW_SORT: &str = "projects.rowid";

const LABEL_CHARS: u64 = 100;
const COLOR_INDEX_MAX: u64 = 63;

const COLUMNS: &str = "p.id, p.cwd, p.name, o.label, o.mascot, o.color_index, o.custom_color, \
     COALESCE(o.archived, 0), COALESCE(o.listed, 0), o.identity, o.icon";

pub fn catalog(conn: &Connection, app: &str) -> Result<Vec<HostProject>, OrganizationError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM projects p LEFT JOIN organization_projects o \
         ON o.app = ?1 AND o.project_id = p.id ORDER BY p.name, p.id"
    ))?;
    let rows = stmt.query_map([app], project_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(crate) fn listed(conn: &Connection, app: &str) -> Result<Vec<HostProject>, OrganizationError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM projects p JOIN organization_projects o \
         ON o.app = ?1 AND o.project_id = p.id WHERE o.listed = 1 ORDER BY o.sort, p.rowid"
    ))?;
    let rows = stmt.query_map([app], project_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(crate) fn project(
    conn: &Connection,
    app: &str,
    id: &str,
) -> Result<HostProject, OrganizationError> {
    conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM projects p LEFT JOIN organization_projects o \
         ON o.app = ?1 AND o.project_id = p.id WHERE p.id = ?2"
    ))?
    .query_row([app, id], project_row)
    .optional()?
    .ok_or_else(|| OrganizationError::ProjectNotFound(id.to_owned()))
}

fn project_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HostProject> {
    Ok(HostProject {
        id: row.get(0)?,
        cwd: row.get(1)?,
        name: row.get(2)?,
        label: row.get(3)?,
        mascot: row.get(4)?,
        color_index: row.get(5)?,
        custom_color: row.get(6)?,
        archived: row.get(7)?,
        unlisted: !row.get::<_, bool>(8)?,
        identity: row
            .get::<_, Option<String>>(9)?
            .map(|value| match value.as_str() {
                "none" => ProjectIdentity::None,
                "icon" => ProjectIdentity::Icon,
                "mascot" => ProjectIdentity::Mascot,
                "logo" => ProjectIdentity::Logo,
                _ => ProjectIdentity::Unknown,
            }),
        icon: row.get(10)?,
        logo_revision: None,
        repository_key: None,
    })
}

pub(crate) fn list(tx: &Transaction<'_>, app: &str, id: &str) -> Result<bool, OrganizationError> {
    let was = tx
        .prepare_cached(
            "SELECT listed FROM organization_projects WHERE app = ?1 AND project_id = ?2",
        )?
        .query_row([app, id], |row| row.get::<_, bool>(0))
        .optional()?;
    if was == Some(true) {
        return Ok(false);
    }
    tx.prepare_cached(&format!(
        "INSERT INTO organization_projects (app, project_id, listed, sort) \
         SELECT ?1, id, 1, {NEW_SORT} FROM projects WHERE id = ?2 \
         ON CONFLICT (app, project_id) DO UPDATE SET listed = 1"
    ))?
    .execute([app, id])?;
    Ok(true)
}

pub(crate) fn update(
    tx: &Transaction<'_>,
    app: &str,
    change: Change,
) -> Result<HostProject, OrganizationError> {
    let mut fields = project(tx, app, &change.project_id)?;
    let id = change.project_id.clone();
    change.apply(&mut fields);
    tx.prepare_cached(&format!(
        "INSERT INTO organization_projects (app, project_id, listed, sort, label, mascot, \
         color_index, custom_color, archived, identity, icon) \
         SELECT ?1, id, 0, {NEW_SORT}, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM projects WHERE id = ?2 \
         ON CONFLICT (app, project_id) DO UPDATE SET label = excluded.label, \
         mascot = excluded.mascot, color_index = excluded.color_index, \
         custom_color = excluded.custom_color, archived = excluded.archived, \
         identity = excluded.identity, icon = excluded.icon"
    ))?
    .execute(params![
        app,
        id,
        fields.label,
        fields.mascot,
        fields.color_index,
        fields.custom_color,
        fields.archived,
        fields.identity.map(|identity| match identity {
            ProjectIdentity::None => "none",
            ProjectIdentity::Icon => "icon",
            ProjectIdentity::Mascot => "mascot",
            ProjectIdentity::Logo => "logo",
            ProjectIdentity::Unknown => "unknown",
        }),
        fields.icon
    ])?;
    project(tx, app, &id)
}

#[derive(Clone)]
pub(crate) struct ProjectsFeeds {
    feeds: Arc<Mutex<HashMap<AppId, ProjectsFeed>>>,
    logos: ProjectLogos,
    pub(crate) repositories: super::repositories::Repositories,
}

impl ProjectsFeeds {
    pub(crate) fn new(logos: ProjectLogos) -> ProjectsFeeds {
        ProjectsFeeds {
            feeds: Arc::default(),
            logos,
            repositories: super::repositories::Repositories::default(),
        }
    }

    pub(crate) fn feed(&self, app: AppId) -> ProjectsFeed {
        let mut feeds = self.feeds.lock().unwrap_or_else(PoisonError::into_inner);
        feeds
            .entry(app)
            .or_insert_with(|| {
                ProjectsFeed::new(app, self.logos.clone(), self.repositories.clone())
            })
            .clone()
    }

    pub(crate) async fn published(&self, store: &Store) {
        let feeds: Vec<ProjectsFeed> = self
            .feeds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        for feed in feeds {
            feed.published(store).await;
        }
    }
}

#[derive(Clone)]
pub(crate) struct ProjectsFeed {
    app: AppId,
    logos: ProjectLogos,
    repositories: super::repositories::Repositories,
    topic: Arc<watch::Sender<TopicItem>>,
    revision: Arc<tokio::sync::Mutex<u64>>,
}

impl ProjectsFeed {
    fn new(
        app: AppId,
        logos: ProjectLogos,
        repositories: super::repositories::Repositories,
    ) -> ProjectsFeed {
        ProjectsFeed {
            app,
            logos,
            repositories,
            topic: Arc::new(watch::Sender::new(TopicItem {
                data: serde_json::Value::Array(Vec::new()).into(),
                cursor: "0".to_owned(),
            })),
            revision: Arc::new(tokio::sync::Mutex::new(0)),
        }
    }

    async fn publish(&self, store: &Store) -> Result<(), OrganizationError> {
        let mut revision = self.revision.lock().await;
        let app = self.app;
        let logos = self.logos.clone();
        let mut projects = read(store, move |conn| {
            let mut projects = catalog(conn, app.as_str())?;
            logos.decorate(app.as_str(), &mut projects)?;
            Ok(projects)
        })
        .await?;
        self.repositories.decorate(&mut projects).await;
        let data = serde_json::to_value(projects).map_err(|error| {
            OrganizationError::Wire(BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode the projects: {error}"),
            ))
        })?;
        let next = *revision + 1;
        if self.topic.send_if_modified(|current| {
            let changed = *revision == 0 || current.data != data;
            if changed {
                *current = TopicItem {
                    data: data.into(),
                    cursor: next.to_string(),
                };
            }
            changed
        }) {
            *revision = next;
        }
        Ok(())
    }

    async fn published(&self, store: &Store) {
        if let Err(error) = self.publish(store).await {
            let error = BackendError::from(error);
            tracing::warn!(event = "projects.publish_failed", error_kind = %error.cause(), "cannot publish the projects: {}", error.message);
        }
    }

    pub(crate) async fn subscribe(
        &self,
        store: &Store,
    ) -> Result<watch::Receiver<TopicItem>, OrganizationError> {
        self.publish(store).await?;
        Ok(self.topic.subscribe())
    }
}

pub(crate) struct Change {
    project_id: String,
    label: Field<String>,
    mascot: Field<String>,
    identity: Option<ProjectIdentity>,
    icon: Field<String>,
    color: Field<Color>,
    archived: Option<bool>,
}

enum Field<T> {
    Keep,
    Set(T),
    Clear,
}

enum Color {
    Index(u32),
    Custom(String),
}

impl Change {
    pub(crate) fn of(params: ProjectUpdateParams) -> Result<Change, OrganizationError> {
        if params.identity == Some(ProjectIdentity::Unknown) {
            return Err(OrganizationError::InvalidParams(
                "invalid identity".to_owned(),
            ));
        }
        let icon = field(params.icon, params.clear_icon, "invalid_params", |icon| {
            if is_mascot_id(&icon) {
                Ok(icon)
            } else {
                Err(OrganizationError::InvalidParams(format!(
                    "invalid icon {icon:?}: expected 1 to 32 of a-z, 0-9 and -"
                )))
            }
        })?;
        let label = field(params.label, params.clear_label, "invalid_label", |label| {
            check_label(&label)
        })?;
        let mascot = field(
            params.mascot,
            params.clear_mascot,
            "invalid_mascot",
            |mascot| check_mascot(&mascot).map(|()| mascot),
        )?;
        let color = match (params.color_index, params.custom_color, params.clear_color) {
            (None, None, false) => Field::Keep,
            (None, None, true) => Field::Clear,
            (Some(index), None, false) => Field::Set(Color::Index(check_color_index(index)?)),
            (None, Some(custom), false) => Field::Set(Color::Custom(check_custom_color(custom)?)),
            _ => {
                return Err(invalid(
                    "invalid_color",
                    "Give the project one color, a palette index or a custom color, or clear it.",
                ));
            }
        };
        Ok(Change {
            project_id: params.project_id,
            label,
            mascot,
            identity: params.identity,
            icon,
            color,
            archived: params.archived,
        })
    }

    fn apply(self, project: &mut HostProject) {
        if let Some(identity) = self.identity {
            project.identity = Some(identity);
        }
        match self.icon {
            Field::Keep => {}
            Field::Set(icon) => project.icon = Some(icon),
            Field::Clear => project.icon = None,
        }
        match self.label {
            Field::Keep => {}
            Field::Set(label) => project.label = Some(label),
            Field::Clear => project.label = None,
        }
        match self.mascot {
            Field::Keep => {}
            Field::Set(mascot) => project.mascot = Some(mascot),
            Field::Clear => project.mascot = None,
        }
        match self.color {
            Field::Keep => {}
            Field::Set(Color::Index(index)) => {
                project.color_index = Some(index);
                project.custom_color = None;
            }
            Field::Set(Color::Custom(custom)) => {
                project.color_index = None;
                project.custom_color = Some(custom);
            }
            Field::Clear => {
                project.color_index = None;
                project.custom_color = None;
            }
        }
        if let Some(archived) = self.archived {
            project.archived = archived;
        }
    }
}

fn field<T>(
    value: Option<T>,
    clear: bool,
    reason: &'static str,
    check: impl FnOnce(T) -> Result<T, OrganizationError>,
) -> Result<Field<T>, OrganizationError> {
    match (value, clear) {
        (None, false) => Ok(Field::Keep),
        (None, true) => Ok(Field::Clear),
        (Some(value), false) => check(value).map(Field::Set),
        (Some(_), true) => Err(invalid(reason, "Give a value or clear it, not both.")),
    }
}

fn check_label(label: &str) -> Result<String, OrganizationError> {
    let label = label.trim();
    if label.is_empty() {
        return Err(invalid("invalid_label", "A project label can't be blank."));
    }
    if label.chars().any(char::is_control) {
        return Err(invalid(
            "invalid_label",
            "A project label can't hold a control character.",
        ));
    }
    let chars = label.chars().count() as u64;
    if chars > LABEL_CHARS {
        return Err(OrganizationError::Wire(
            BackendError::limit(
                LimitExceeded {
                    name: "label_chars",
                    limit: LABEL_CHARS,
                    actual: chars,
                },
                "A project label is too long:",
            )
            .with_reason("invalid_label"),
        ));
    }
    Ok(label.to_owned())
}

fn check_mascot(mascot: &str) -> Result<(), OrganizationError> {
    if is_mascot_id(mascot) {
        return Ok(());
    }
    Err(invalid(
        "invalid_mascot",
        &format!("{mascot:?} isn't a mascot id: 1 to 32 of a-z, 0-9 and -."),
    ))
}

fn check_color_index(index: u32) -> Result<u32, OrganizationError> {
    if u64::from(index) <= COLOR_INDEX_MAX {
        return Ok(index);
    }
    Err(OrganizationError::Wire(
        BackendError::limit(
            LimitExceeded {
                name: "color_index",
                limit: COLOR_INDEX_MAX,
                actual: u64::from(index),
            },
            "The project's palette has no such color:",
        )
        .with_reason("invalid_color"),
    ))
}

fn check_custom_color(color: String) -> Result<String, OrganizationError> {
    let valid = color.len() == 7
        && color.starts_with('#')
        && color[1..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if valid {
        return Ok(color);
    }
    Err(invalid(
        "invalid_color",
        &format!("{color:?} isn't a color: # and six lowercase hex digits."),
    ))
}

fn invalid(reason: &'static str, message: &str) -> OrganizationError {
    OrganizationError::Wire(BackendError::new(ErrorCode::BadRequest, message).with_reason(reason))
}
