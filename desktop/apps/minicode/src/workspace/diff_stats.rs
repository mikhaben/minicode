use minicode_connection::minicode_protocol::git::{GitCwdParams, GitDiffStats, GitDiffStatsMethod};

use super::*;

type Key = (Option<String>, String);

#[derive(Default)]
pub struct DiffStats {
    key: Option<Key>,
    shown: Option<GitDiffStats>,
    reading: Option<crate::source_control::resource::Binding<GitDiffStats>>,
    projects: HashMap<String, Option<crate::source_control::resource::Binding<GitDiffStats>>>,
}

pub fn shown_counts(stats: Option<&GitDiffStats>) -> Option<(u64, u64)> {
    stats
        .filter(|stats| stats.additions > 0 || stats.deletions > 0)
        .map(|stats| (stats.additions, stats.deletions))
}

impl Workspace {
    pub(crate) fn follow_project_diff_stats(
        &mut self,
        paths: HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        self.diff_stats
            .projects
            .retain(|path, _| paths.contains(path));
        for path in paths {
            let (env, cwd) = host_path(&path);
            let Some(machine) = self.machine_of(env.as_deref()) else {
                continue;
            };
            let source = crate::source_control::resource::method::<GitDiffStatsMethod>(
                &machine,
                &cwd,
                GitCwdParams { cwd: cwd.clone() },
                cx,
            );
            crate::source_control::resource::follow(
                self.diff_stats.projects.entry(path).or_default(),
                source,
                |_, _, cx| cx.notify(),
                cx,
            );
        }
    }

    pub(super) fn project_diff_counts(&self, path: &str, cx: &gpui::App) -> Option<(u64, u64)> {
        let binding = self.diff_stats.projects.get(path)?.as_ref()?;
        shown_counts(binding.source.read(cx).snapshot.data.as_ref())
    }

    fn diff_stats_key(&self, cx: &gpui::App) -> Option<Key> {
        if !self.column_open(cx) {
            return None;
        }
        let root = self.tree_root(cx)?;
        let (env, path) = host_path(&root);
        (path != "~").then_some((env, path))
    }

    pub(super) fn follow_diff_stats(&mut self, cx: &mut Context<Self>) {
        let key = self.diff_stats_key(cx);
        if key == self.diff_stats.key {
            return;
        }
        self.diff_stats = DiffStats {
            key,
            projects: std::mem::take(&mut self.diff_stats.projects),
            ..DiffStats::default()
        };
        self.read_diff_stats(cx);
    }

    pub(super) fn reread_diff_stats(&mut self, cx: &mut Context<Self>) {
        self.read_diff_stats(cx);
    }

    pub(super) fn changes_counts(&self) -> Option<(u64, u64)> {
        shown_counts(self.diff_stats.shown.as_ref())
    }

    fn show_diff_stats(&mut self, stats: GitDiffStats, cx: &mut Context<Self>) {
        if self.diff_stats.shown.as_ref() != Some(&stats) {
            self.diff_stats.shown = Some(stats);
            cx.notify();
        }
    }

    fn read_diff_stats(&mut self, cx: &mut Context<Self>) {
        let Some((env, cwd)) = self.diff_stats.key.clone() else {
            return;
        };
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return;
        };
        let source = crate::source_control::resource::method::<GitDiffStatsMethod>(
            &machine,
            &cwd,
            GitCwdParams { cwd: cwd.clone() },
            cx,
        );
        self.diff_stats.shown = source.read(cx).snapshot.data.clone();
        crate::source_control::resource::follow(
            &mut self.diff_stats.reading,
            source,
            |workspace, snapshot, cx| {
                if let Some(stats) = &snapshot.data {
                    workspace.show_diff_stats(stats.clone(), cx);
                }
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rail::changes_label;

    fn stats(additions: u64, deletions: u64) -> GitDiffStats {
        GitDiffStats {
            files: 1,
            additions,
            deletions,
        }
    }

    #[test]
    fn the_changes_tab_names_only_the_counts_it_has() {
        let label =
            |additions, deletions| changes_label(shown_counts(Some(&stats(additions, deletions))));
        assert_eq!(label(14, 4), "Changes +14 -4");
        assert_eq!(label(0, 4), "Changes -4");
        assert_eq!(label(14, 0), "Changes +14");
        assert_eq!(label(0, 0), "Changes");
        assert_eq!(changes_label(shown_counts(None)), "Changes");
    }
}
