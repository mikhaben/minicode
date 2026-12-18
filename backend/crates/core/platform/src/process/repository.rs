pub fn remote_repository<T>(listed: &str, matches: impl Fn(&str) -> Option<T>) -> Option<T> {
    let mut first = None;
    for line in listed.lines() {
        let Some((key, remote)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if key.is_empty() || remote.trim_start().is_empty() {
            continue;
        }
        let Some(repository) = matches(remote.trim_start()) else {
            continue;
        };
        if key == "remote.origin.url" {
            return Some(repository);
        }
        first.get_or_insert(repository);
    }
    first
}

pub fn repository_key(remote: &str) -> Option<String> {
    let remote = remote.trim();
    if remote.to_ascii_lowercase().starts_with("file:") {
        return None;
    }
    let (host, path) = if let Some((scheme, rest)) = remote.split_once("://") {
        if !["ssh", "https", "http", "git"].contains(&scheme.to_ascii_lowercase().as_str()) {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        let authority = authority.rsplit('@').next()?;
        let host = if authority.starts_with('[') {
            &authority[..=authority.find(']')?]
        } else {
            authority.split(':').next()?
        };
        (host, path.split(['?', '#']).next()?)
    } else {
        let separator = if let Some(start) = remote.find('[') {
            start + remote[start..].find(']')? + 1
        } else {
            remote.find(':')?
        };
        if remote.as_bytes().get(separator) != Some(&b':') {
            return None;
        }
        let (authority, path) = (&remote[..separator], &remote[separator + 1..]);
        if authority.len() == 1 || authority.contains(['/', '\\']) {
            return None;
        }
        (authority.rsplit('@').next()?, path)
    };
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return None;
    }
    let path = path.trim_matches('/').to_ascii_lowercase();
    let path = path.strip_suffix(".git").unwrap_or(&path);
    let parts: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() < 2
        || parts
            .iter()
            .any(|part| part.chars().any(char::is_whitespace))
    {
        return None;
    }
    Some(format!("{}/{}", host.to_ascii_lowercase(), parts.join("/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_identity_merges_ssh_https_case_and_git_suffix_but_not_local_remotes() {
        for remote in [
            "git@GitHub.com:Owner/Repo.git",
            "https://github.com/owner/repo",
            "ssh://git@GITHUB.com:22/Owner/Repo.git/",
        ] {
            assert_eq!(
                repository_key(remote).as_deref(),
                Some("github.com/owner/repo")
            );
        }
        for remote in [
            "/work/repo",
            "../repo",
            "file:///work/repo",
            "C:/work/repo",
            "host:repo",
        ] {
            assert_eq!(repository_key(remote), None, "{remote}");
        }
    }

    #[test]
    fn repository_identity_prefers_origin_and_falls_back_to_a_nonlocal_remote() {
        assert_eq!(
            remote_repository(
                "remote.upstream.url git@host:a/first\nremote.origin.url https://host/a/origin.git",
                repository_key
            )
            .as_deref(),
            Some("host/a/origin")
        );
        assert_eq!(
            remote_repository(
                "remote.origin.url file:///a/local\nremote.other.url git@host:a/other",
                repository_key
            )
            .as_deref(),
            Some("host/a/other")
        );
    }
}
