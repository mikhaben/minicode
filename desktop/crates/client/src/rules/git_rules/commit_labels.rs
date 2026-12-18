use super::graph::{GraphRef, LaneColor, remote_of};

pub const LABELS_SHOWN: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelKind {
    Branch,
    Remote,
    Tag,
}

impl LabelKind {
    fn of(kind: &str) -> Self {
        match kind {
            "tag" => LabelKind::Tag,
            "remote" => LabelKind::Remote,
            _ => LabelKind::Branch,
        }
    }

    fn word(self) -> &'static str {
        match self {
            LabelKind::Branch => "Branch",
            LabelKind::Remote => "Remote branch",
            LabelKind::Tag => "Tag",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitLabel {
    pub name: String,
    pub kind: LabelKind,
    pub remote: Option<String>,
    pub color: Option<LaneColor>,
}

impl CommitLabel {
    pub fn spoken(&self) -> String {
        match &self.remote {
            Some(remote) => format!("{} {} and its remote {remote}", self.kind.word(), self.name),
            None => format!("{} {}", self.kind.word(), self.name),
        }
    }
}

pub fn commit_labels(refs: &[GraphRef], branch: Option<&str>) -> Vec<CommitLabel> {
    let mut folded: Vec<Option<usize>> = vec![None; refs.len()];
    for (index, item) in refs.iter().enumerate() {
        if item.kind != "local" {
            continue;
        }
        if let Some(remote) = refs.iter().enumerate().position(|(other, candidate)| {
            folded[other].is_none()
                && candidate.kind == "remote"
                && remote_of(&candidate.name, &item.name)
        }) {
            folded[remote] = Some(index);
        }
    }
    let mut labels: Vec<(u8, CommitLabel)> = refs
        .iter()
        .enumerate()
        .filter(|(index, _)| folded[*index].is_none())
        .map(|(index, item)| {
            let remote = folded
                .iter()
                .position(|local| *local == Some(index))
                .map(|remote| refs[remote].name.clone());
            let label = CommitLabel {
                name: item.name.clone(),
                kind: LabelKind::of(&item.kind),
                remote,
                color: item.color,
            };
            (rank(item, branch), label)
        })
        .collect();
    labels.sort_by_key(|(rank, _)| *rank);
    labels.into_iter().map(|(_, label)| label).collect()
}

fn rank(item: &GraphRef, branch: Option<&str>) -> u8 {
    let current = branch.is_some_and(|branch| match item.kind.as_str() {
        "local" => item.name == branch,
        "remote" => remote_of(&item.name, branch),
        _ => false,
    });
    match (current, item.kind.as_str()) {
        (true, "local") => 0,
        (true, _) => 1,
        (false, "tag") => 2,
        _ => 3,
    }
}

pub fn spoken_labels(labels: &[CommitLabel]) -> String {
    labels
        .iter()
        .map(CommitLabel::spoken)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, kind: &str) -> GraphRef {
        GraphRef {
            name: name.into(),
            kind: kind.into(),
            color: None,
        }
    }

    fn named(labels: &[CommitLabel]) -> Vec<(&str, LabelKind, Option<&str>)> {
        labels
            .iter()
            .map(|label| (label.name.as_str(), label.kind, label.remote.as_deref()))
            .collect()
    }

    #[test]
    fn a_tag_beside_branches_is_kept_and_comes_before_them() {
        let labels = commit_labels(
            &[
                item("feature", "local"),
                item("v1.0", "tag"),
                item("other", "local"),
            ],
            Some("main"),
        );
        assert_eq!(
            named(&labels),
            [
                ("v1.0", LabelKind::Tag, None),
                ("feature", LabelKind::Branch, None),
                ("other", LabelKind::Branch, None),
            ]
        );
    }

    #[test]
    fn the_current_branch_and_its_remote_fold_into_one_label_ahead_of_the_rest() {
        let labels = commit_labels(
            &[
                item("feature", "local"),
                item("v2.4", "tag"),
                item("origin/main", "remote"),
                item("main", "local"),
            ],
            Some("main"),
        );
        assert_eq!(
            named(&labels),
            [
                ("main", LabelKind::Branch, Some("origin/main")),
                ("v2.4", LabelKind::Tag, None),
                ("feature", LabelKind::Branch, None),
            ]
        );
        assert_eq!(
            spoken_labels(&labels),
            "Branch main and its remote origin/main, Tag v2.4, Branch feature"
        );
    }

    #[test]
    fn the_current_remote_without_its_branch_leads_as_a_remote_label() {
        let labels = commit_labels(
            &[item("v1.0", "tag"), item("origin/main", "remote")],
            Some("main"),
        );
        assert_eq!(
            named(&labels),
            [
                ("origin/main", LabelKind::Remote, None),
                ("v1.0", LabelKind::Tag, None),
            ]
        );
    }

    #[test]
    fn a_branch_folds_one_matching_remote_and_keeps_other_remotes_apart() {
        let labels = commit_labels(
            &[
                item("feature", "local"),
                item("origin/feature", "remote"),
                item("upstream/feature", "remote"),
                item("origin/other", "remote"),
            ],
            None,
        );
        assert_eq!(
            named(&labels),
            [
                ("feature", LabelKind::Branch, Some("origin/feature")),
                ("upstream/feature", LabelKind::Remote, None),
                ("origin/other", LabelKind::Remote, None),
            ]
        );
    }

    #[test]
    fn a_remote_matches_a_branch_only_as_one_remote_name_a_slash_and_the_branch() {
        let labels = commit_labels(
            &[
                item("fix", "local"),
                item("origin/team/fix", "remote"),
                item("origin/release/main", "remote"),
                item("v1.0", "tag"),
            ],
            Some("main"),
        );
        assert_eq!(
            named(&labels),
            [
                ("v1.0", LabelKind::Tag, None),
                ("fix", LabelKind::Branch, None),
                ("origin/team/fix", LabelKind::Remote, None),
                ("origin/release/main", LabelKind::Remote, None),
            ],
            "a deeper remote name folded into a branch or ranked as the current branch's remote"
        );
        assert!(remote_of("origin/team/fix", "team/fix"));
        assert!(!remote_of("fix", "fix"));
        assert!(!remote_of("/fix", "fix"));
    }
}
