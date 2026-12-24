//! The workspace's file methods (part 3 task 4.1; behavior `MC/host/modules/workspace/files.ts`).
//!
//! Paths are absolute, or start with `~`, which names the daemon's home folder; a path is never
//! empty and never holds NUL (`bad_request`, reason `path_invalid` or `path_not_absolute`). A
//! relative path is never resolved against the daemon's working folder. A
//! missing path fails `not_found`, a refused permission `forbidden`, an existing target
//! `conflict` with reason `path_exists`; other OS failures are `internal`, naming the operation,
//! the path and the OS error. Each method documents its other refusals.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::traits::{Attrs, Method};

/// One path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileParams {
    #[schemars(length(min = 1))]
    pub path: String,
}

/// The path a mutation produced or acted on, with `~` expanded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FilePath {
    pub path: String,
}

/// `files.listDir`: a folder's entries, folders first, then by name with numbers in numeric
/// order (`chapter-9` before `chapter-10`). `.DS_Store` is left out. `ignored` follows Git's
/// rules inside a repository and the folder's nearest `.gitignore` names elsewhere; `.git` is
/// always ignored. A symbolic link to a folder counts as a folder.
pub struct FilesListDir;

impl Method for FilesListDir {
    const NAME: &'static str = "files.listDir";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FileParams;
    type Result = DirListing;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DirListing {
    pub entries: Vec<DirEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub ignored: bool,
}

/// `files.listProjectFiles`: the files of a project, for quick open and mentions: Git's tracked
/// and untracked files that aren't ignored, or else a walk that skips dependency and build
/// folders and the root `.gitignore` names. At most 20,000 files (`max_project_files`), with
/// `truncated` set when more were left out. The home folder, `/` and system roots list nothing.
pub struct FilesListProjectFiles;

impl Method for FilesListProjectFiles {
    const NAME: &'static str = "files.listProjectFiles";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProjectFilesParams;
    type Result = ProjectFiles;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFilesParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFiles {
    /// `cwd` with `~` expanded; `files` are relative to it.
    pub root: String,
    /// Paths relative to `root`, `/`-separated.
    pub files: Vec<String>,
    pub truncated: bool,
}

/// `files.readText`: a file's text for editing. Fails `limit_exceeded` past 8 MiB
/// (`max_text_file_bytes`), `bad_request` with reason `not_a_file`, `binary_file` (a NUL byte)
/// or `not_utf8`. A byte-order mark is kept.
pub struct FilesReadText;

impl Method for FilesReadText {
    const NAME: &'static str = "files.readText";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FileParams;
    type Result = FileText;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileText {
    pub content: String,
}

/// `files.readBytes`: a range of a file's bytes, for a preview, an inline attachment or an
/// explicit large media preview. The file's size is checked against the purpose's limit first:
/// 25 MiB for `preview` (`max_preview_bytes`), 20 MiB for `attach`
/// (`max_attachment_embed_bytes`), or 256 MiB for `media` (`max_media_bytes`, a bounded size
/// class matching the phone temporary media cache budget; it enforces the same permissions and
/// `within` checks and does not assert file type). A chunk holds at most 512 KiB; every chunk
/// but the last is a multiple of 3 bytes, so the base64 of the chunks joins into the file's.
/// Fails `bad_request` with reason `not_a_file`, `offset_past_end` when `offset` is past the
/// file's size, `purpose_unknown` for an unknown purpose, or `outside_folder` when the file
/// isn't inside `within`.
pub struct FilesReadBytes;

impl Method for FilesReadBytes {
    const NAME: &'static str = "files.readBytes";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ReadBytesParams;
    type Result = FileBytes;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReadBytesParams {
    #[schemars(length(min = 1))]
    pub path: String,
    pub purpose: ReadPurpose,
    /// Where the chunk starts; 0 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    /// A folder the file must be inside once links are resolved, for a read an untrusted
    /// document asks for, such as a Markdown image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<String>,
}

/// Which size limit a read is held to (`preview`, `attach` or `media`). A purpose a newer
/// client names decodes as `unknown` and fails `bad_request` with reason `purpose_unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReadPurpose {
    Preview,
    Attach,
    Media,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileBytes {
    /// The chunk in standard base64 with padding.
    pub data: String,
    /// Where the next chunk starts.
    pub offset: u64,
    /// The file's size when the chunk was read.
    pub size: u64,
    /// This chunk ends the file.
    pub eof: bool,
}

/// `files.stat`: each path's modification time, for an editor's change check.
pub struct FilesStat;

impl Method for FilesStat {
    const NAME: &'static str = "files.stat";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = StatParams;
    type Result = FileTimes;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StatParams {
    /// At most 64 paths (`max_stat_files`).
    #[schemars(length(max = 64))]
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileTimes {
    /// One per path, in order.
    pub files: Vec<FileTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileTime {
    /// The path as given.
    pub path: String,
    /// Milliseconds since the Unix epoch, floored; absent when the path is no file or can't be
    /// read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<u64>,
}

/// `files.inspect`: the size and kind of each path that exists, for attaching; missing paths
/// are left out.
pub struct FilesInspect;

impl Method for FilesInspect {
    const NAME: &'static str = "files.inspect";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = InspectParams;
    type Result = PathInfos;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InspectParams {
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PathInfos {
    pub files: Vec<PathInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PathInfo {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

/// `files.writeText`: saves a file atomically through a temporary sibling, keeping its mode. A
/// symbolic link is followed and stays a link. A new file gets the user's mask. With `expected`,
/// the save fails `conflict` with reason `file_changed`, leaving the file alone, unless the file
/// still reads as `expected`. Fails `limit_exceeded` past 8 MiB (`max_text_file_bytes`), and
/// `bad_request` with reason `is_directory`.
pub struct FilesWriteText;

impl Method for FilesWriteText {
    const NAME: &'static str = "files.writeText";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = WriteTextParams;
    type Result = FilePath;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WriteTextParams {
    #[schemars(length(min = 1))]
    pub path: String,
    pub content: String,
    /// The text the client last read; absent saves unconditionally.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
}

/// `files.create`: a new empty file or folder `name` under `parent`; `name` may hold `/` to
/// create missing folders on the way, each with the user's mask. Fails `conflict` with reason
/// `path_exists`, and `bad_request` with reason `name_invalid`.
pub struct FilesCreate;

impl Method for FilesCreate {
    const NAME: &'static str = "files.create";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = CreateParams;
    type Result = FilePath;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateParams {
    #[schemars(length(min = 1))]
    pub parent: String,
    #[schemars(length(min = 1))]
    pub name: String,
    pub is_dir: bool,
}

/// `files.rename`: gives `path` the new `name` in its folder (`name` may hold `/` to move it
/// below). A change of letter case alone works on a case-insensitive file system. The rename
/// never replaces: a target that exists, or appears meanwhile, fails `conflict` with reason
/// `path_exists`, and a file system that can't rename without replacing fails `unsupported`
/// with reason `no_replace_unsupported`. Also fails `bad_request` with reason `name_invalid` or
/// `into_itself`.
pub struct FilesRename;

impl Method for FilesRename {
    const NAME: &'static str = "files.rename";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = RenameParams;
    type Result = FilePath;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RenameParams {
    #[schemars(length(min = 1))]
    pub path: String,
    #[schemars(length(min = 1))]
    pub name: String,
}

/// `files.copy`: copies a file or folder into `destParent`, following symbolic links, under the
/// first free name of `x`, `x copy`, `x copy 2`, … (the extension stays last). A command (D87):
/// a repeated `commandId` joins the copy in flight or replays its result, so a lost answer never
/// makes a second copy. A failed copy removes what it wrote. Fails `bad_request` with reason
/// `into_itself`, `not_a_directory`, `unsupported_file_type` (a socket or pipe) or
/// `symlink_cycle`.
pub struct FilesCopy;

impl Method for FilesCopy {
    const NAME: &'static str = "files.copy";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = TransferParams;
    type Result = FilePath;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransferParams {
    #[schemars(length(min = 1))]
    pub from: String,
    #[schemars(length(min = 1))]
    pub dest_parent: String,
}

/// `files.move`: moves a file or folder into `destParent` under its own name; moving it where it
/// already is succeeds unchanged. Like `files.rename` it never replaces: `conflict` with reason
/// `path_exists`, or `unsupported` with reason `no_replace_unsupported`. Also fails
/// `bad_request` with reason `into_itself` or `not_a_directory`.
pub struct FilesMove;

impl Method for FilesMove {
    const NAME: &'static str = "files.move";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = TransferParams;
    type Result = FilePath;
}

/// `files.delete`: deletes a file, a symbolic link (not its target) or a folder with everything
/// in it.
pub struct FilesDelete;

impl Method for FilesDelete {
    const NAME: &'static str = "files.delete";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FileParams;
    type Result = FilePath;
}
