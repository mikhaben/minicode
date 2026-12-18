use std::cmp::Ordering;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildOrder {
    pub version: Option<String>,
    pub committed_at: Option<i64>,
}

pub fn compare(a: &BuildOrder, b: &BuildOrder) -> Option<Ordering> {
    let (Some(a_version), Some(a_time), Some(b_version), Some(b_time)) = (
        a.version.as_deref(),
        a.committed_at,
        b.version.as_deref(),
        b.committed_at,
    ) else {
        return None;
    };
    let (Ok(a_version), Ok(b_version)) = (
        semver::Version::parse(a_version),
        semver::Version::parse(b_version),
    ) else {
        return None;
    };
    Some(
        a_version
            .cmp_precedence(&b_version)
            .then(a_time.cmp(&b_time)),
    )
}

pub fn strictly_newer(local: &BuildOrder, remote: &BuildOrder) -> bool {
    compare(local, remote) == Some(Ordering::Greater)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Same,
    Newer,
    Older,
    Unordered,
}

impl Standing {
    pub fn as_str(self) -> &'static str {
        match self {
            Standing::Same => "same",
            Standing::Newer => "newer",
            Standing::Older => "older",
            Standing::Unordered => "unordered",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Build<'a> {
    pub build_id: &'a str,
    pub order: &'a BuildOrder,
    pub clean_commit: Option<&'a str>,
}

pub fn standing(candidate: &Build<'_>, other: &Build<'_>) -> Standing {
    let same_clean_commit = candidate.order.version.is_some()
        && candidate.order.version == other.order.version
        && candidate.clean_commit.is_some()
        && candidate.clean_commit == other.clean_commit;
    if candidate.build_id == other.build_id || same_clean_commit {
        return Standing::Same;
    }
    match compare(candidate.order, other.order) {
        Some(Ordering::Greater) => Standing::Newer,
        Some(Ordering::Less) => Standing::Older,
        Some(Ordering::Equal) | None => Standing::Unordered,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn described<'a>(
        build_id: &'a str,
        order: &'a BuildOrder,
        commit: Option<&'a str>,
    ) -> Build<'a> {
        Build {
            build_id,
            order,
            clean_commit: commit,
        }
    }

    #[test]
    fn one_clean_commit_is_the_same_build_and_a_tie_is_unordered() {
        let at_five = build("0.2.0-dev", Some(5));
        let at_six = build("0.2.0-dev", Some(6));
        let next_version = build("0.3.0-dev", Some(5));
        let same = |a: Build<'_>, b: Build<'_>| standing(&a, &b);
        assert_eq!(
            same(
                described("x", &at_five, None),
                described("x", &at_five, None)
            ),
            Standing::Same
        );
        assert_eq!(
            same(
                described("x", &at_five, Some("c1")),
                described("y", &at_five, Some("c1"))
            ),
            Standing::Same
        );
        assert_eq!(
            same(
                described("x", &at_five, Some("c1")),
                described("y", &next_version, Some("c1"))
            ),
            Standing::Older
        );
        assert_eq!(
            same(
                described("x", &at_five, Some("c1")),
                described("y", &at_five, Some("c2"))
            ),
            Standing::Unordered
        );
        assert_eq!(
            same(
                described("x", &at_five, None),
                described("y", &at_five, None)
            ),
            Standing::Unordered
        );
        assert_eq!(
            same(
                described("x", &at_six, Some("c2")),
                described("y", &at_five, Some("c1"))
            ),
            Standing::Newer
        );
        assert_eq!(
            same(
                described("x", &at_five, Some("c1")),
                described("y", &at_six, Some("c2"))
            ),
            Standing::Older
        );
        let unstamped = BuildOrder {
            version: Some("0.2.0-dev".to_owned()),
            committed_at: None,
        };
        assert_eq!(
            same(
                described("x", &unstamped, None),
                described("y", &at_five, Some("c1"))
            ),
            Standing::Unordered
        );
    }

    fn build(version: &str, committed_at: Option<i64>) -> BuildOrder {
        BuildOrder {
            version: Some(version.to_owned()),
            committed_at,
        }
    }

    #[test]
    fn only_a_strictly_newer_build_by_version_then_commit_time_updates() {
        let newer = strictly_newer;
        assert!(newer(&build("0.2.0", Some(1)), &build("0.1.0", Some(9))));
        assert!(!newer(&build("0.1.0", Some(9)), &build("0.2.0", Some(1))));
        assert!(newer(
            &build("0.1.0", Some(1)),
            &build("0.1.0-rc.1", Some(9))
        ));
        assert!(newer(&build("0.1.0", Some(6)), &build("0.1.0", Some(5))));
        assert!(!newer(&build("0.1.0", Some(5)), &build("0.1.0", Some(5))));
        assert!(!newer(&build("0.1.0", Some(4)), &build("0.1.0", Some(5))));
        assert!(!newer(
            &build("0.1.0+b", Some(5)),
            &build("0.1.0+a", Some(5))
        ));
        assert!(!newer(&build("0.2.0", None), &build("0.1.0", Some(1))));
        assert!(!newer(&build("0.2.0", Some(1)), &build("0.1.0", None)));
        assert!(!newer(&BuildOrder::default(), &build("0.1.0", Some(1))));
        assert!(!newer(&build("0.1.0", Some(9)), &BuildOrder::default()));
        assert!(!newer(&build("next", Some(9)), &build("0.1.0", Some(1))));
        assert!(!newer(&build("0.2.0", Some(9)), &build("0.1", Some(1))));
    }

    #[test]
    fn compare_is_none_without_both_versions_and_both_commit_times() {
        assert_eq!(
            compare(&build("0.2.0-dev", Some(1)), &build("0.2.0-dev", Some(2))),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare(&build("0.2.0-dev", Some(1)), &build("0.2.0-dev", Some(1))),
            Some(Ordering::Equal)
        );
        assert_eq!(
            compare(&build("0.1.0", Some(9)), &build("0.2.0-dev", Some(1))),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare(&build("0.2.0-dev", Some(1)), &build("0.2.0-dev", None)),
            None
        );
        assert_eq!(
            compare(&build("next", Some(1)), &build("0.2.0-dev", Some(1))),
            None
        );
    }
}
