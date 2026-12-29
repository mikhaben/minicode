use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use sha2::{Digest, Sha256};

use crate::policy::JOB_BUNDLE_BYTES;
use crate::snapshot::{is_secret_path, sha256_file};

pub const INCLUDES_DIR_NAME: &str = ".minicode-includes";

const ALLOWED_SYSTEM_PREFIXES: [&str; 8] = [
    "/bin",
    "/sbin",
    "/usr",
    "/opt/homebrew",
    "/System",
    "/Library/Developer",
    "/Applications",
    "/dev",
];

const INLINE_REFUSED_PREFIXES: [&str; 5] = ["~/", "/Users", "/tmp", "/private", "/var/folders"];

const SECRET_ENV_SUBSTRINGS: [&str; 5] = ["TOKEN", "SECRET", "PASSWORD", "CREDENTIAL", "KEY"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedInclude {
    pub name: String,
    pub local_path: PathBuf,
    pub archive_path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    pub remote_rel: String,
}

pub fn is_refused_env_name(name: &str) -> bool {
    if name.starts_with("MINICODE_CLI_") {
        return true;
    }
    let upper = name.to_ascii_uppercase();
    SECRET_ENV_SUBSTRINGS
        .iter()
        .any(|needle| upper.contains(needle))
}

pub fn validate_env(
    env: &BTreeMap<String, String>,
    inline_env: &[String],
) -> Result<(), BackendError> {
    let mut unsent: Vec<&str> = inline_env
        .iter()
        .map(String::as_str)
        .filter(|name| !env.contains_key(*name))
        .collect();
    unsent.sort_unstable();
    unsent.dedup();
    if !unsent.is_empty() {
        let flags = unsent
            .iter()
            .map(|name| format!("--env {name}"))
            .collect::<Vec<_>>()
            .join(" ");
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "inline environment variable(s) not forwarded to remote machine ({}); add {flags} to send them",
                unsent.join(", ")
            ),
        )
        .with_reason("env_not_sent"));
    }
    let mut refused: Vec<&str> = env
        .keys()
        .map(String::as_str)
        .filter(|name| is_refused_env_name(name))
        .collect();
    refused.sort_unstable();
    if !refused.is_empty() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "refusing to send secret-looking environment variable(s): {}",
                refused.join(", ")
            ),
        )
        .with_reason("secret_env_refused"));
    }
    Ok(())
}

pub fn prepare_includes(
    include_paths: &[String],
    checkout_root: &Path,
    home_dir: Option<&Path>,
    temp_dir: &Path,
    staging_dir: &Path,
) -> Result<Vec<PreparedInclude>, BackendError> {
    if include_paths.is_empty() {
        return Ok(Vec::new());
    }
    fs::create_dir_all(staging_dir).map_err(io_failed)?;
    let canon_checkout =
        fs::canonicalize(checkout_root).unwrap_or_else(|_| checkout_root.to_path_buf());
    let canon_cache = home_dir
        .map(|home| home.join(".cache"))
        .and_then(|cache| fs::canonicalize(&cache).ok().or(Some(cache)));
    let canon_tmp = fs::canonicalize(temp_dir).unwrap_or_else(|_| temp_dir.to_path_buf());

    let mut prepared = Vec::with_capacity(include_paths.len());
    let mut total_bytes: u64 = 0;

    for (index, raw) in include_paths.iter().enumerate() {
        let candidate = expand_tilde(raw, home_dir);
        let candidate = if candidate.is_absolute() {
            candidate
        } else {
            canon_checkout.join(candidate)
        };
        let meta = fs::symlink_metadata(&candidate).map_err(|error| {
            BackendError::new(
                ErrorCode::BadRequest,
                format!(
                    "cannot read --include path {}: {error}",
                    candidate.display()
                ),
            )
            .with_reason("include_not_found")
        })?;
        if meta.file_type().is_symlink() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("refusing symlink in --include: {}", candidate.display()),
            )
            .with_reason("include_symlink_refused"));
        }
        let canon = fs::canonicalize(&candidate).map_err(io_failed)?;
        let allowed_root = canon.starts_with(&canon_checkout)
            || canon_cache
                .as_ref()
                .is_some_and(|cache| canon.starts_with(cache))
            || canon.starts_with(&canon_tmp);
        if !allowed_root {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!(
                    "--include path {} must lie inside the checkout, ~/.cache or the temporary folder",
                    candidate.display()
                ),
            )
            .with_reason("include_outside_allowed"));
        }
        if is_inside_other_git_repo(&canon, &canon_checkout) {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!(
                    "--include path {} lies inside another Git repository",
                    candidate.display()
                ),
            )
            .with_reason("include_other_repo"));
        }

        let file_name = canon
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty() && !n.contains('/') && *n != "." && *n != "..")
            .unwrap_or("item");
        let name = format!("inc-{index}");
        let archive_path = staging_dir.join(format!("{name}.tar"));
        let mut archive_file = File::create(&archive_path).map_err(io_failed)?;
        let mut tar_builder = tar::Builder::new(&mut archive_file);
        tar_builder.follow_symlinks(false);

        let mut secret_hits = Vec::new();
        pack_include_entry(
            &mut tar_builder,
            &canon,
            Path::new(file_name),
            &mut total_bytes,
            &mut secret_hits,
        )?;
        if !secret_hits.is_empty() {
            let _ = fs::remove_file(&archive_path);
            secret_hits.sort();
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!(
                    "refusing secret-looking file(s) in --include: {}",
                    secret_hits.join(", ")
                ),
            )
            .with_reason("secret_file_refused"));
        }
        tar_builder.finish().map_err(io_failed)?;
        drop(tar_builder);
        drop(archive_file);

        let archive_bytes = fs::metadata(&archive_path).map_err(io_failed)?.len();
        if archive_bytes > JOB_BUNDLE_BYTES {
            let _ = fs::remove_file(&archive_path);
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "job_bundle_bytes",
                    limit: JOB_BUNDLE_BYTES,
                    actual: archive_bytes,
                },
                "--include archive exceeds limit:",
            ));
        }
        let sha256 = sha256_file(&archive_path)?;
        prepared.push(PreparedInclude {
            name: name.clone(),
            local_path: canon,
            archive_path,
            bytes: archive_bytes,
            sha256,
            remote_rel: format!("{INCLUDES_DIR_NAME}/{name}/{file_name}"),
        });
    }

    Ok(prepared)
}

fn pack_include_entry<W: std::io::Write>(
    builder: &mut tar::Builder<W>,
    src: &Path,
    rel: &Path,
    total_bytes: &mut u64,
    secret_hits: &mut Vec<String>,
) -> Result<(), BackendError> {
    let meta = fs::symlink_metadata(src).map_err(io_failed)?;
    if meta.file_type().is_symlink() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("refusing symlink in --include: {}", src.display()),
        )
        .with_reason("include_symlink_refused"));
    }
    if meta.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(src)
            .map_err(io_failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(io_failed)?;
        entries.sort_by_key(|entry| entry.file_name());
        if entries.is_empty() {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(0o755);
            header.set_mtime(0);
            header.set_cksum();
            builder
                .append_data(&mut header, rel, std::io::empty())
                .map_err(io_failed)?;
        }
        for entry in entries {
            let child_src = entry.path();
            let child_rel = rel.join(entry.file_name());
            pack_include_entry(builder, &child_src, &child_rel, total_bytes, secret_hits)?;
        }
        return Ok(());
    }
    if !meta.is_file() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("refusing special file in --include: {}", src.display()),
        )
        .with_reason("include_special_file"));
    }
    if is_secret_path(src) {
        secret_hits.push(rel.display().to_string());
        return Ok(());
    }
    *total_bytes = total_bytes.saturating_add(meta.len());
    if *total_bytes > JOB_BUNDLE_BYTES {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "job_bundle_bytes",
                limit: JOB_BUNDLE_BYTES,
                actual: *total_bytes,
            },
            "included files exceed limit:",
        ));
    }
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(meta.len());
    let mode = if meta.permissions().mode() & 0o111 != 0 {
        0o755
    } else {
        0o644
    };
    header.set_mode(mode);
    header.set_mtime(0);
    header.set_cksum();
    let mut file = File::open(src).map_err(io_failed)?;
    builder
        .append_data(&mut header, rel, &mut file)
        .map_err(io_failed)?;
    Ok(())
}

fn is_inside_other_git_repo(path: &Path, own_checkout: &Path) -> bool {
    if path.starts_with(own_checkout) {
        let mut cursor = Some(path);
        while let Some(dir) = cursor {
            if dir == own_checkout {
                return false;
            }
            if dir.join(".git").exists() {
                return true;
            }
            cursor = dir.parent();
        }
        return false;
    }
    let mut cursor = if path.is_dir() {
        Some(path)
    } else {
        path.parent()
    };
    while let Some(dir) = cursor {
        if dir.join(".git").exists() {
            return true;
        }
        cursor = dir.parent();
    }
    false
}

fn expand_tilde(raw: &str, home_dir: Option<&Path>) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = home_dir
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

pub fn rewrite_arguments(
    argv: &[String],
    checkout_root: &Path,
    caller_cwd: &Path,
    includes: &[PreparedInclude],
    home_dir: Option<&Path>,
    workspace_placeholder: &str,
) -> Result<Vec<String>, BackendError> {
    let canon_checkout =
        fs::canonicalize(checkout_root).unwrap_or_else(|_| checkout_root.to_path_buf());
    let canon_cwd = fs::canonicalize(caller_cwd).unwrap_or_else(|_| caller_cwd.to_path_buf());
    let mut out = Vec::with_capacity(argv.len());
    let mut refused = Vec::new();
    let mut prev_was_dash_c = false;

    for arg in argv {
        if prev_was_dash_c {
            prev_was_dash_c = false;
            let rewritten = rewrite_inline_text(
                arg,
                checkout_root,
                &canon_checkout,
                &canon_cwd,
                includes,
                workspace_placeholder,
                &mut refused,
            );
            out.push(rewritten);
            continue;
        }
        if arg == "-c" || arg == "-lc" {
            prev_was_dash_c = true;
            out.push(arg.clone());
            continue;
        }
        if let Some((flag, value)) = split_long_flag(arg) {
            if !value.starts_with('/')
                && !value.starts_with("~/")
                && !value.starts_with('-')
                && let Some(mapped) =
                    map_include_path(&canon_cwd.join(value), includes, workspace_placeholder)
            {
                out.push(format!("{flag}={mapped}"));
                continue;
            }
            let rewritten_val = rewrite_inline_text(
                value,
                checkout_root,
                &canon_checkout,
                &canon_cwd,
                includes,
                workspace_placeholder,
                &mut refused,
            );
            out.push(format!("{flag}={rewritten_val}"));
            continue;
        }
        if let Some((name, value)) = split_env_assignment(arg) {
            if !value.starts_with('/')
                && !value.starts_with("~/")
                && !value.starts_with('-')
                && let Some(mapped) =
                    map_include_path(&canon_cwd.join(value), includes, workspace_placeholder)
            {
                out.push(format!("{name}={mapped}"));
                continue;
            }
            let rewritten_val = rewrite_inline_text(
                value,
                checkout_root,
                &canon_checkout,
                &canon_cwd,
                includes,
                workspace_placeholder,
                &mut refused,
            );
            out.push(format!("{name}={rewritten_val}"));
            continue;
        }
        if arg.starts_with('/') || arg.starts_with("~/") {
            let expanded = expand_tilde(arg, home_dir);
            if let Some(mapped) = map_known_path(
                &expanded,
                checkout_root,
                &canon_checkout,
                includes,
                workspace_placeholder,
            ) {
                out.push(mapped);
            } else if is_allowed_system_path(arg) {
                out.push(arg.clone());
            } else {
                refused.push(arg.clone());
            }
            continue;
        }
        if !arg.starts_with('-')
            && !includes.is_empty()
            && let Some(mapped) =
                map_include_path(&canon_cwd.join(arg), includes, workspace_placeholder)
        {
            out.push(mapped);
            continue;
        }
        out.push(arg.clone());
    }

    if !refused.is_empty() {
        refused.sort();
        refused.dedup();
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "arguments reference local paths not available on the remote machine: {}",
                refused.join(", ")
            ),
        )
        .with_reason("local_paths"));
    }
    Ok(out)
}

fn split_long_flag(arg: &str) -> Option<(&str, &str)> {
    if !arg.starts_with("--") {
        return None;
    }
    arg.split_once('=')
}

fn split_env_assignment(arg: &str) -> Option<(&str, &str)> {
    let (name, value) = arg.split_once('=')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some((name, value))
}

fn is_allowed_system_path(path: &str) -> bool {
    ALLOWED_SYSTEM_PREFIXES.iter().any(|prefix| {
        path == *prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn map_include_path(
    candidate: &Path,
    includes: &[PreparedInclude],
    workspace_placeholder: &str,
) -> Option<String> {
    let resolved = fs::canonicalize(candidate).unwrap_or_else(|_| normalize_lexical(candidate));
    for inc in includes {
        if let Ok(rel) = resolved.strip_prefix(&inc.local_path) {
            return Some(if rel.as_os_str().is_empty() {
                format!("{workspace_placeholder}/{}", inc.remote_rel)
            } else {
                format!(
                    "{workspace_placeholder}/{}/{}",
                    inc.remote_rel,
                    rel.to_string_lossy()
                )
            });
        }
    }
    None
}

fn map_known_path(
    candidate: &Path,
    checkout_root: &Path,
    canon_checkout: &Path,
    includes: &[PreparedInclude],
    workspace_placeholder: &str,
) -> Option<String> {
    if let Some(mapped) = map_include_path(candidate, includes, workspace_placeholder) {
        return Some(mapped);
    }
    let resolved = fs::canonicalize(candidate).unwrap_or_else(|_| normalize_lexical(candidate));
    for root in [canon_checkout, checkout_root] {
        if let Ok(rel) = resolved.strip_prefix(root) {
            return Some(if rel.as_os_str().is_empty() {
                workspace_placeholder.to_owned()
            } else {
                format!("{workspace_placeholder}/{}", rel.to_string_lossy())
            });
        }
        if let Ok(rel) = candidate.strip_prefix(root) {
            return Some(if rel.as_os_str().is_empty() {
                workspace_placeholder.to_owned()
            } else {
                format!("{workspace_placeholder}/{}", rel.to_string_lossy())
            });
        }
    }
    None
}

fn rewrite_inline_text(
    text: &str,
    checkout_root: &Path,
    canon_checkout: &Path,
    canon_cwd: &Path,
    includes: &[PreparedInclude],
    workspace_placeholder: &str,
    refused: &mut Vec<String>,
) -> String {
    let mut result = text.to_owned();
    for inc in includes {
        let target = format!("{workspace_placeholder}/{}", inc.remote_rel);
        let inc_str = inc.local_path.to_string_lossy();
        if !inc_str.is_empty() {
            result = replace_path_component(&result, inc_str.as_ref(), &target);
        }
        if let Ok(rel) = inc.local_path.strip_prefix(canon_cwd) {
            let rel_str = rel.to_string_lossy();
            if !rel_str.is_empty() {
                result = replace_path_component(&result, &format!("./{rel_str}"), &target);
                result = replace_path_component(&result, rel_str.as_ref(), &target);
            }
        }
    }
    for root in [canon_checkout, checkout_root] {
        let root_str = root.to_string_lossy();
        if !root_str.is_empty() {
            result = replace_path_component(&result, root_str.as_ref(), workspace_placeholder);
        }
    }
    for prefix in INLINE_REFUSED_PREFIXES {
        if contains_path_prefix(&result, prefix) {
            refused.push(text.to_owned());
            break;
        }
    }
    result
}

fn replace_path_component(text: &str, needle: &str, replacement: &str) -> String {
    let needle = needle.trim_end_matches('/');
    if needle.is_empty() {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut offset = 0;
    while let Some(rel_pos) = text[offset..].find(needle) {
        let start = offset + rel_pos;
        let end = start + needle.len();
        let before_ok = start == 0
            || matches!(
                bytes[start - 1],
                b' ' | b'\t'
                    | b'\n'
                    | b'\r'
                    | b'"'
                    | b'\''
                    | b'='
                    | b':'
                    | b'('
                    | b';'
                    | b','
                    | b'>'
                    | b'<'
                    | b'|'
                    | b'&'
                    | b'`'
            );
        let after_ok = end == bytes.len()
            || matches!(
                bytes[end],
                b'/' | b' '
                    | b'\t'
                    | b'\n'
                    | b'\r'
                    | b'"'
                    | b'\''
                    | b';'
                    | b')'
                    | b','
                    | b':'
                    | b'>'
                    | b'<'
                    | b'|'
                    | b'&'
                    | b'`'
            );
        if before_ok && after_ok {
            out.push_str(&text[offset..start]);
            out.push_str(replacement);
            offset = end;
        } else {
            out.push_str(&text[offset..=start]);
            offset = start + 1;
        }
    }
    out.push_str(&text[offset..]);
    out
}

fn contains_path_prefix(text: &str, prefix: &str) -> bool {
    let mut offset = 0;
    while let Some(pos) = text[offset..].find(prefix) {
        let abs = offset + pos;
        let boundary_ok = abs == 0
            || matches!(
                text.as_bytes()[abs - 1],
                b' ' | b'\t'
                    | b'\n'
                    | b'\r'
                    | b'"'
                    | b'\''
                    | b'='
                    | b':'
                    | b'('
                    | b';'
                    | b','
                    | b'>'
                    | b'<'
                    | b'|'
                    | b'&'
                    | b'`'
            );
        let after = abs + prefix.len();
        let tail_ok = prefix.ends_with('/')
            || after == text.len()
            || matches!(
                text.as_bytes()[after],
                b'/' | b' '
                    | b'\t'
                    | b'\n'
                    | b'\r'
                    | b'"'
                    | b'\''
                    | b';'
                    | b')'
                    | b','
                    | b'>'
                    | b'<'
                    | b'|'
                    | b'&'
                    | b'`'
            );
        if boundary_ok && tail_ok {
            return true;
        }
        offset = abs + 1;
    }
    false
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

pub fn workspace_key(origin_env: &str, project_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(origin_env.as_bytes());
    hasher.update(b":");
    hasher.update(project_id.as_bytes());
    let digest = hex::encode(hasher.finalize());
    digest[..32].to_owned()
}

fn io_failed(error: std::io::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("include I/O error: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_validation_refuses_unsent_inline_and_secret_names() {
        let mut env = BTreeMap::new();
        env.insert("RUSTFLAGS".to_owned(), "-Dwarnings".to_owned());
        let err = validate_env(&env, &["FOO".to_owned()]).unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("env_not_sent"));
        assert!(err.message.contains("--env FOO"));

        env.insert("GITHUB_TOKEN".to_owned(), "abc".to_owned());
        let err = validate_env(&env, &[]).unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("secret_env_refused"));
        assert!(err.message.contains("GITHUB_TOKEN"));

        let mut cli_env = BTreeMap::new();
        cli_env.insert("MINICODE_CLI_TOKEN".to_owned(), "xyz".to_owned());
        let err = validate_env(&cli_env, &[]).unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("secret_env_refused"));
    }

    #[test]
    fn argument_rewriting_allows_system_paths_regexes_and_refuses_local_paths() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("repo");
        fs::create_dir_all(&checkout).unwrap();
        let sub = checkout.join("scripts/check.sh");
        let argv = vec![
            "/bin/zsh".to_owned(),
            "-c".to_owned(),
            "grep /foo/ README.md".to_owned(),
            sub.display().to_string(),
            "--filter=/bar/".to_owned(),
        ];
        let rewritten =
            rewrite_arguments(&argv, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap();
        assert_eq!(rewritten[0], "/bin/zsh");
        assert_eq!(rewritten[2], "grep /foo/ README.md");
        assert_eq!(rewritten[3], "$WORKSPACE/scripts/check.sh");
        assert_eq!(rewritten[4], "--filter=/bar/");

        let bad_inline = vec![
            "/bin/zsh".to_owned(),
            "-c".to_owned(),
            "cat /Users/alice/secret.txt".to_owned(),
        ];
        let err = rewrite_arguments(&bad_inline, &checkout, &checkout, &[], None, "$WORKSPACE")
            .unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("local_paths"));

        let bad_arg = vec!["cargo".to_owned(), "/var/custom/file".to_owned()];
        let err =
            rewrite_arguments(&bad_arg, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("local_paths"));

        let sibling = dir.path().join("repo-old/a.txt");
        let sibling_argv = vec![
            "/bin/sh".to_owned(),
            "-c".to_owned(),
            format!("cat {}", sibling.display()),
        ];
        let err = rewrite_arguments(&sibling_argv, &checkout, &checkout, &[], None, "$WORKSPACE")
            .unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("local_paths"));

        let env_argv = vec![
            format!("CONFIG={}", sub.display()),
            "cargo".to_owned(),
            "test".to_owned(),
        ];
        let rewritten =
            rewrite_arguments(&env_argv, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap();
        assert_eq!(rewritten[0], "CONFIG=$WORKSPACE/scripts/check.sh");

        let bad_env = vec!["CONFIG=/var/custom/file".to_owned(), "cargo".to_owned()];
        let err =
            rewrite_arguments(&bad_env, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("local_paths"));

        let shell_ops = vec![
            "/bin/sh".to_owned(),
            "-c".to_owned(),
            format!(
                "cd {}&& make >{}/out.log",
                checkout.display(),
                checkout.display()
            ),
        ];
        let rewritten =
            rewrite_arguments(&shell_ops, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap();
        assert_eq!(rewritten[2], "cd $WORKSPACE&& make >$WORKSPACE/out.log");
    }

    #[test]
    fn relative_includes_and_spaces_or_unicode_names_pack_and_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("repo");
        let staging = dir.path().join("staging");
        let fixtures = checkout.join("fixtures");
        fs::create_dir_all(&fixtures).unwrap();
        fs::write(fixtures.join("data.bin"), b"abc").unwrap();
        let spaced = checkout.join("test data café.json");
        fs::write(&spaced, b"{}").unwrap();

        let prepared = prepare_includes(
            &["fixtures".to_owned(), "test data café.json".to_owned()],
            &checkout,
            None,
            dir.path(),
            &staging,
        )
        .unwrap();
        assert_eq!(prepared[0].name, "inc-0");
        assert_eq!(prepared[1].name, "inc-1");
        assert_eq!(
            prepared[1].remote_rel,
            ".minicode-includes/inc-1/test data café.json"
        );

        let argv = vec![
            "tool".to_owned(),
            "fixtures/data.bin".to_owned(),
            "--input=fixtures/data.bin".to_owned(),
            "DATA=test data café.json".to_owned(),
        ];
        let rewritten =
            rewrite_arguments(&argv, &checkout, &checkout, &prepared, None, "$WORKSPACE").unwrap();
        assert_eq!(
            rewritten[1],
            "$WORKSPACE/.minicode-includes/inc-0/fixtures/data.bin"
        );
        assert_eq!(
            rewritten[2],
            "--input=$WORKSPACE/.minicode-includes/inc-0/fixtures/data.bin"
        );
        assert_eq!(
            rewritten[3],
            "DATA=$WORKSPACE/.minicode-includes/inc-1/test data café.json"
        );
    }

    #[test]
    fn prepare_includes_preserves_executable_bit() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("repo");
        let staging = dir.path().join("staging");
        let unpack = dir.path().join("unpack");
        fs::create_dir_all(&checkout).unwrap();
        let script = dir.path().join("run.sh");
        fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let prepared = prepare_includes(
            &[script.display().to_string()],
            &checkout,
            None,
            dir.path(),
            &staging,
        )
        .unwrap();
        assert_eq!(prepared.len(), 1);
        let archive = fs::File::open(&prepared[0].archive_path).unwrap();
        let mut tar = tar::Archive::new(archive);
        tar.unpack(&unpack).unwrap();
        let mode = fs::metadata(unpack.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0, "expected executable bit to be preserved");
    }

    #[test]
    fn prepare_includes_rejects_other_git_repo_and_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("repo");
        let other = dir.path().join("other");
        let staging = dir.path().join("staging");
        fs::create_dir_all(&checkout).unwrap();
        fs::create_dir_all(other.join(".git")).unwrap();
        fs::write(other.join("data.txt"), "hello").unwrap();

        let err = prepare_includes(
            &[other.join("data.txt").display().to_string()],
            &checkout,
            None,
            dir.path(),
            &staging,
        )
        .unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("include_other_repo"));

        let secret = checkout.join(".env.local");
        fs::write(&secret, "SECRET=1").unwrap();
        let err = prepare_includes(
            &[secret.display().to_string()],
            &checkout,
            None,
            dir.path(),
            &staging,
        )
        .unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("secret_file_refused"));
    }
}
