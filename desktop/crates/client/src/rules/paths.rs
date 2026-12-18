use minicode_display::paths::pretty_cwd;
use minicode_kernel::js_trim;

pub fn trim_slash(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() { "/" } else { trimmed }
}

pub fn path_key(path: &str) -> &str {
    trim_slash(path)
}

pub fn project_name(cwd: &str) -> &str {
    if cwd.is_empty() || pretty_cwd(cwd) == "~" {
        return "~";
    }
    let trimmed = trim_slash(cwd);
    trimmed
        .split('/')
        .rfind(|part| !part.is_empty())
        .unwrap_or(trimmed)
}

pub fn parent_path(path: &str) -> &str {
    let trimmed = trim_slash(path);
    match trimmed.rfind('/') {
        Some(index) if index > 0 => &trimmed[..index],
        _ => "/",
    }
}

pub fn pretty_parent(path: &str) -> String {
    pretty_cwd(parent_path(path))
}

pub fn join_path(parent: &str, relative: &str) -> String {
    let mut out = trim_slash(parent).to_owned();
    for part in relative
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        if part == ".." {
            out = parent_path(&out).to_owned();
        } else if out == "/" {
            out = format!("/{part}");
        } else {
            out = format!("{out}/{part}");
        }
    }
    out
}

pub fn is_extensionless_file_name(value: &str) -> bool {
    ["dockerfile", "makefile", "gemfile", "license"]
        .iter()
        .any(|name| value.eq_ignore_ascii_case(name))
}

fn has_file_extension(value: &str) -> bool {
    let Some(dot) = value.rfind('.') else {
        return false;
    };
    let extension = &value[dot + 1..];
    let mut chars = extension.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && extension.len() <= 12
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '+')
}

pub fn looks_like_file_path(value: &str) -> bool {
    value.contains('/') || is_extensionless_file_name(value) || has_file_extension(value)
}

pub(crate) fn remote_root(cwd: &str) -> Option<&str> {
    let rest = cwd.strip_prefix("remote://")?;
    let slash = rest.find('/').filter(|index| *index > 0)?;
    Some(&cwd[.."remote://".len() + slash + 1])
}

pub(crate) fn home_dir_from_cwd(cwd: &str) -> Option<String> {
    let root = remote_root(cwd);
    let local = match root {
        Some(root) => format!("/{}", &cwd[root.len()..]),
        None => cwd.to_owned(),
    };
    let trimmed = trim_slash(&local);
    if trimmed == "~" {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() >= 2 && (parts[0] == "Users" || parts[0] == "home") {
        let home = format!("/{}/{}", parts[0], parts[1]);
        return Some(match root {
            Some(root) => format!("{root}{}", &home[1..]),
            None => home,
        });
    }
    None
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_location_suffix(suffix: &str) -> bool {
    if let Some(rest) = suffix.strip_prefix(':') {
        return match rest.split_once(':') {
            Some((line, column)) => all_digits(line) && all_digits(column),
            None => all_digits(rest),
        };
    }
    if let Some(rest) = suffix.strip_prefix("#L") {
        return match rest.split_once("-L") {
            Some((line, end)) => all_digits(line) && all_digits(end),
            None => all_digits(rest),
        };
    }
    false
}

fn without_location(value: &str) -> &str {
    value
        .char_indices()
        .filter(|(_, c)| *c == ':' || *c == '#')
        .find(|(index, _)| is_location_suffix(&value[*index..]))
        .map_or(value, |(index, _)| &value[..index])
}

pub(crate) fn percent_decoded(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = value.get(index + 1..index + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub(crate) fn has_url_scheme(value: &str) -> bool {
    let Some(colon) = value.find(':') else {
        return false;
    };
    let scheme = &value[..colon];
    let mut chars = scheme.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

pub fn resolve_workspace_path(href: &str, cwd: Option<&str>, home: Option<&str>) -> Option<String> {
    let mut value = without_location(js_trim(href)).to_owned();
    if js_trim(href).is_empty() {
        return None;
    }
    let file_url = value.starts_with("file://");
    if file_url {
        value = value["file://".len()..].to_owned();
        if value.starts_with("localhost/") {
            value = value["localhost".len()..].to_owned();
        }
        if let Some(decoded) = percent_decoded(&value) {
            value = decoded;
        }
    }
    let cwd = cwd.filter(|cwd| !cwd.is_empty());
    let remote = cwd.and_then(remote_root);
    if remote.is_some_and(|root| value.starts_with(root)) {
        return Some(value);
    }
    if file_url && value.starts_with(['/', '\\']) && value[1..].starts_with(['/', '\\']) {
        return None;
    }
    if value == "~" || value.starts_with("~/") {
        let home = match remote {
            Some(_) => cwd.and_then(home_dir_from_cwd),
            None => home
                .map(|home| trim_slash(home).to_owned())
                .or_else(|| cwd.and_then(home_dir_from_cwd)),
        }?;
        value = if value == "~" {
            home
        } else {
            join_path(&home, &value[2..])
        };
    }
    if remote.is_some_and(|root| value.starts_with(root)) {
        return Some(value);
    }
    if has_url_scheme(&value)
        || value.is_empty()
        || value == "."
        || value.starts_with(['#', '?'])
        || value.contains("://")
        || !looks_like_file_path(&value)
    {
        return None;
    }
    if let Some(absolute) = value.strip_prefix('/') {
        return Some(match remote {
            Some(root) => format!("{root}{}", absolute.trim_start_matches('/')),
            None => value,
        });
    }
    match cwd {
        Some(cwd) if cwd != "~" => Some(join_path(cwd, &value)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{path_key, project_name, resolve_workspace_path, trim_slash};

    #[test]
    fn trailing_slashes_go_but_the_root_stays() {
        assert_eq!(trim_slash("/a/b//"), "/a/b");
        assert_eq!(trim_slash("/"), "/");
        assert_eq!(trim_slash("///"), "/");
        assert_eq!(path_key("/work/beta/"), "/work/beta");
    }

    #[test]
    fn a_project_is_named_by_its_last_folder_and_home_is_a_tilde() {
        assert_eq!(project_name("/Users/me/app/"), "app");
        assert_eq!(project_name("remote://m2/tmp/agent-work"), "agent-work");
        assert_eq!(project_name("/Users/me"), "~");
        assert_eq!(project_name("/home/me/"), "~");
        assert_eq!(project_name("~"), "~");
        assert_eq!(project_name(""), "~");
        assert_eq!(project_name("/"), "/");
        assert_eq!(project_name("/Users"), "Users");
    }

    #[test]
    fn a_home_reference_uses_the_machines_home_and_a_remote_project_its_own() {
        assert_eq!(
            resolve_workspace_path("~/notes.md", Some("/srv/app"), Some("/Users/me/")),
            Some("/Users/me/notes.md".into())
        );
        assert_eq!(
            resolve_workspace_path("~/notes.md", Some("/srv/app"), None),
            None
        );
        assert_eq!(
            resolve_workspace_path(
                "~/notes.md",
                Some("remote://m2/home/ann/app"),
                Some("/Users/me")
            ),
            Some("remote://m2/home/ann/notes.md".into())
        );
    }
}
