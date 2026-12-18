use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::AppId;
use super::traits::{Attrs, Method, Topic, TopicKind};

fn is_false(value: &bool) -> bool {
    !*value
}

/// A project: a folder sessions run in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostProject {
    pub id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_key: Option<String>,
    /// The folder's name.
    pub name: String,
    /// The name the owner gave the project, shown instead of the folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The project's mascot, an id of the apps' shared list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mascot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<ProjectIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The revision of the machine's logo image for the project; `projects.logo.get` reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo_revision: Option<String>,
    /// The project's color: an index into the apps' palette, or `customColor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_index: Option<u32>,
    /// The project's own color, `#rrggbb` in lowercase hex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_color: Option<String>,
    /// Hidden from the apps' lists until unarchived; its sessions stay.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// Registered for work but never added by the user (`projects.add`): absent from the apps'
    /// project choices, while its sessions stay reachable.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unlisted: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProjectIdentity {
    #[default]
    None,
    Icon,
    Mascot,
    Logo,
    #[serde(other)]
    Unknown,
}

/// `projects.list`: every project on this machine, ordered by name, unlisted ones included.
pub struct ProjectsList;

impl Method for ProjectsList {
    const NAME: &'static str = "projects.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectsListParams;
    type Result = Vec<HostProject>;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectsListParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `projects.open`: the project of a folder, registered on first open, `unlisted` when new; an
/// open never changes whether an existing project is listed. The folder is named by an absolute
/// path, which the daemon resolves to its real path. Fails `bad_request` with reason
/// `path_not_absolute` or `not_a_directory`, and `not_found` for a path that doesn't exist.
pub struct ProjectsOpen;

impl Method for ProjectsOpen {
    const NAME: &'static str = "projects.open";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectsOpenParams;
    type Result = HostProject;
}

/// `projects.add`: the user adds the folder to their projects. As `projects.open`, registered on
/// first use under its real path, then listed; a project already registered keeps its id and
/// becomes listed. Adding a listed project changes nothing. Fails as `projects.open` does.
pub struct ProjectsAdd;

impl Method for ProjectsAdd {
    const NAME: &'static str = "projects.add";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectsOpenParams;
    type Result = HostProject;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectsOpenParams {
    pub cwd: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `projects.update`: changes project `projectId`'s label, mascot, color or archived flag and
/// answers the project as saved; a field the call leaves out stays as it is. A label is trimmed
/// and is 1 to 100 characters without control characters (`label_chars`); a mascot is 1 to 32 of
/// `a-z 0-9 -`; `colorIndex` is 0 to 63 (`color_index`); `customColor` is `#` and six lowercase hex
/// digits. Setting `colorIndex` clears `customColor` and the other way round, and `clearColor`
/// clears both. A value with its own clear flag, or both colors at once, is refused. Fails
/// `bad_request` with reason `invalid_label`, `invalid_mascot` or `invalid_color`,
/// `limit_exceeded` naming `label_chars` or `color_index`, and `not_found` with
/// `project_not_found`.
pub struct ProjectsUpdate;

impl Method for ProjectsUpdate {
    const NAME: &'static str = "projects.update";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectUpdateParams;
    type Result = HostProject;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateParams {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<ProjectIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_icon: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_label: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mascot: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_mascot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_color: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_color: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectsTopicParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `projects`, a `value` topic: every project as `projects.list` has it for the app, again after
/// each open that registers one, each `projects.add` that lists one and each `projects.update`.
pub struct ProjectsTopic;

impl Topic for ProjectsTopic {
    const NAME: &'static str = "projects";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectsTopicParams;
    type Snapshot = Vec<HostProject>;
    type Event = Vec<HostProject>;
}

/// A project logo's image format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ProjectLogoType {
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/gif")]
    Gif,
    #[serde(rename = "image/webp")]
    Webp,
    #[serde(rename = "image/svg+xml")]
    Svg,
    #[serde(other, rename = "unknown")]
    Unknown,
}

/// `projects.logo.set`: keeps `data` as project `projectId`'s logo on the machine, replacing any
/// earlier one, sets its identity to `logo` and answers the project as saved. The image is at most
/// 2 MiB (`logo_bytes`) and must be of `contentType`. Fails `limit_exceeded` naming `logo_bytes`,
/// `bad_request` with reason `invalid_logo` for an `unknown` type or data that isn't base64 or an
/// image of its type, and `not_found` with `project_not_found`.
pub struct ProjectsLogoSet;

impl Method for ProjectsLogoSet {
    const NAME: &'static str = "projects.logo.set";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectLogoSetParams;
    type Result = HostProject;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLogoSetParams {
    pub project_id: String,
    pub content_type: ProjectLogoType,
    /// The image's bytes in standard base64 with padding.
    #[schemars(length(max = 2_796_204))]
    pub data: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `projects.logo.get`: project `projectId`'s logo. Fails `not_found` with `project_not_found`,
/// or with `logo_not_found` for a project without one.
pub struct ProjectsLogoGet;

impl Method for ProjectsLogoGet {
    const NAME: &'static str = "projects.logo.get";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectLogoParams;
    type Result = ProjectLogo;
}

/// `projects.logo.clear`: removes project `projectId`'s logo and answers the project as saved; its
/// identity stays. Clearing a project without a logo changes nothing. Fails `not_found` with
/// `project_not_found`.
pub struct ProjectsLogoClear;

impl Method for ProjectsLogoClear {
    const NAME: &'static str = "projects.logo.clear";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectLogoParams;
    type Result = HostProject;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLogoParams {
    pub project_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// A project's logo image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLogo {
    /// The project's `logoRevision` for these bytes.
    pub revision: String,
    pub content_type: ProjectLogoType,
    /// The image's bytes in standard base64 with padding.
    pub data: String,
}
