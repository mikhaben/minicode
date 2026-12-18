fn windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    drive || path.starts_with("\\\\") || path.starts_with("//")
}

fn slash(path: &str) -> String {
    if windows_path(path) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

fn trim_slash(path: &str) -> String {
    let slashed = slash(path);
    let trimmed = slashed.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn drive(part: &str) -> bool {
    let bytes = part.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub fn path_key(path: &str) -> String {
    let normalized = trim_slash(path);
    let bytes = normalized.as_bytes();
    let drive_path = bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'/');
    if drive_path || normalized.starts_with("//") {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

pub fn pretty_cwd(cwd: &str) -> String {
    let trimmed = trim_slash(cwd);
    if trimmed == "~" {
        return trimmed;
    }
    let parts: Vec<&str> = trimmed.split('/').filter(|part| !part.is_empty()).collect();
    let home = |skip: usize| {
        let rest = parts[skip..].join("/");
        if rest.is_empty() {
            "~".to_owned()
        } else {
            format!("~/{rest}")
        }
    };
    if parts.len() >= 2 && (parts[0] == "Users" || parts[0] == "home") {
        return home(2);
    }
    if parts.len() >= 3 && drive(parts[0]) && parts[1] == "Users" {
        return home(3);
    }
    trimmed
}

pub fn looks_like_project(path: &str) -> bool {
    if path.is_empty() || path == "/" || path == "~" {
        return false;
    }
    let slashed = slash(path);
    let normalized = match slashed.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    };
    if drive(normalized) || normalized == "/" {
        return false;
    }
    if pretty_cwd(path) == "~" {
        return false;
    }
    !(path.contains(".app/") || path.contains(".app\\"))
}

pub fn display_path<'a>(path: &'a str, cwd: Option<&str>) -> &'a str {
    let normalized = trim_posix_slash(path);
    if let Some(base) = cwd
        .filter(|cwd| !cwd.is_empty())
        .map(trim_posix_slash)
        .filter(|base| *base != "~")
    {
        if normalized == base {
            return normalized
                .split('/')
                .rfind(|segment| !segment.is_empty())
                .unwrap_or(normalized);
        }
        if let Some(rest) = normalized
            .strip_prefix(base)
            .and_then(|rest| rest.strip_prefix('/'))
        {
            return rest;
        }
    }
    normalized
}

fn trim_posix_slash(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() { "/" } else { trimmed }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_inside_the_cwd_is_relative() {
        assert_eq!(
            display_path("/Users/me/app/src/a.ts", Some("/Users/me/app")),
            "src/a.ts"
        );
        assert_eq!(
            display_path("/Users/me/app/src/", Some("/Users/me/app/")),
            "src"
        );
    }

    #[test]
    fn the_cwd_itself_is_its_folder_name() {
        assert_eq!(display_path("/Users/me/app/", Some("/Users/me/app")), "app");
        assert_eq!(display_path("/", Some("/")), "/");
    }

    #[test]
    fn other_paths_stay_unchanged() {
        assert_eq!(
            display_path("/Users/me/app-old/a.ts", Some("/Users/me/app")),
            "/Users/me/app-old/a.ts"
        );
        assert_eq!(display_path("/etc/hosts", None), "/etc/hosts");
        assert_eq!(display_path("~/notes.md", Some("~")), "~/notes.md");
        assert_eq!(display_path("/tmp/a.ts", Some("/")), "/tmp/a.ts");
    }

    #[test]
    fn an_empty_cwd_is_none() {
        assert_eq!(display_path("//a", Some("")), "//a");
        assert_eq!(display_path("/a/b", Some("")), "/a/b");
    }

    #[test]
    fn a_home_folder_reads_as_a_tilde() {
        assert_eq!(pretty_cwd("/Users/me/app/"), "~/app");
        assert_eq!(pretty_cwd("/home/me"), "~");
        assert_eq!(pretty_cwd("C:\\Users\\me\\app"), "~/app");
        assert_eq!(pretty_cwd("C:/Users/me"), "~");
        assert_eq!(pretty_cwd("/srv/app"), "/srv/app");
    }

    #[test]
    fn roots_homes_and_bundles_are_not_projects() {
        for path in [
            "",
            "/",
            "~",
            "C:",
            "C:\\",
            "/Users/me",
            "C:/Users/me/",
            "/Applications/A.app/Contents",
        ] {
            assert!(!looks_like_project(path), "{path}");
        }
        assert!(looks_like_project("/Users/me/app"));
        assert!(looks_like_project("C:\\Users\\me\\app"));
    }
}
