use std::collections::HashSet;

use gpui::{Context, Pixels, Task, point, px};
use minicode_app_client::rules::git_rules::graph::GRAPH_ROW_PX;
use minicode_connection::minicode_protocol::git::{
    GitCommit, GitHistory, GitHistoryCursor, GitHistoryMethod, GitHistoryParams,
};

use super::HistoryGraph;
use super::pages::Pages;

const RELOAD_DEPTH_LIMIT: usize = 2;

pub(super) struct Reload {
    first: GitHistory,
    failed: bool,
    _task: Option<Task<()>>,
}

struct Anchor {
    sha: String,
    within: Pixels,
}

struct Depth {
    anchor: Option<String>,
    below: usize,
    held: usize,
}

impl Depth {
    fn reached(&self, listed: &[GitCommit]) -> bool {
        if listed.len() >= RELOAD_DEPTH_LIMIT * self.held {
            return true;
        }
        match &self.anchor {
            Some(anchor) => listed
                .iter()
                .position(|commit| commit.sha == *anchor)
                .is_some_and(|index| listed.len() - index > self.below),
            None => listed.len() >= self.held,
        }
    }
}

impl HistoryGraph {
    pub(super) fn follow_first_page(&mut self, history: &GitHistory, cx: &mut Context<Self>) {
        if self
            .pages
            .reload
            .as_ref()
            .is_some_and(|reload| reload.first == *history)
        {
            return;
        }
        if self.pages.first.as_ref() == Some(history) {
            if self.pages.reload.take().is_some_and(|reload| reload.failed) {
                self.pages.error = None;
            }
            return;
        }
        if !self.holds_later_pages() || self.top_anchor().is_none() {
            self.pages = Pages::starting_at(history);
            self.set_commits(history.commits.clone());
            self.ask_authors(false, cx);
            return;
        }
        self.reload_to_depth(history.clone(), cx);
    }

    pub(super) fn refresh_held_pages(&mut self, cx: &mut Context<Self>) {
        if let Some(first) = self.pages.first.clone()
            && self.holds_later_pages()
        {
            self.reload_to_depth(first, cx);
        }
    }

    pub(super) fn retry(&mut self, cx: &mut Context<Self>) {
        let failed = self
            .pages
            .reload
            .as_ref()
            .filter(|reload| reload.failed)
            .map(|reload| reload.first.clone());
        match failed {
            Some(first) => self.reload_to_depth(first, cx),
            None => self.load_more(cx),
        }
    }

    fn holds_later_pages(&self) -> bool {
        self.pages
            .first
            .as_ref()
            .is_some_and(|first| self.rows.len() > first.commits.len())
    }

    fn reload_to_depth(&mut self, first: GitHistory, cx: &mut Context<Self>) {
        let anchor = self.top_anchor();
        let depth = Depth {
            below: anchor.as_ref().map_or(0, |anchor| {
                self.rows
                    .iter()
                    .position(|row| row.commit.sha == anchor.sha)
                    .map_or(0, |index| self.rows.len() - index - 1)
            }),
            anchor: anchor.map(|anchor| anchor.sha),
            held: self.rows.len(),
        };
        self.pages.stop_loading();
        self.pages.error = None;
        let target = first.clone();
        let limit = Pages::page_size(&first);
        let task = cx.spawn(async move |graph, cx| {
            let mut listed: HashSet<String> = target
                .commits
                .iter()
                .map(|commit| commit.sha.clone())
                .collect();
            let mut commits = target.commits.clone();
            let mut next = target.next.clone();
            while !depth.reached(&commits)
                && let Some(after) = next.clone()
            {
                let Ok(request) = graph.update(cx, |graph, cx| {
                    graph.machine.request::<GitHistoryMethod>(
                        GitHistoryParams {
                            cwd: graph.cwd.clone(),
                            limit: Some(limit),
                            after: Some(after),
                        },
                        cx,
                    )
                }) else {
                    return;
                };
                match request.await {
                    Ok(page) => {
                        let fresh: Vec<GitCommit> = page
                            .commits
                            .into_iter()
                            .filter(|commit| listed.insert(commit.sha.clone()))
                            .collect();
                        if fresh.is_empty() {
                            next = None;
                            break;
                        }
                        commits.extend(fresh);
                        next = page.next;
                    }
                    Err(error) => {
                        let _ = graph.update(cx, |graph, cx| {
                            graph.reload_failed(super::super::problem(error), cx)
                        });
                        return;
                    }
                }
            }
            let _ = graph.update(cx, |graph, cx| graph.swap_in(target, commits, next, cx));
        });
        self.pages.reload = Some(Reload {
            first,
            failed: false,
            _task: Some(task),
        });
        cx.notify();
    }

    fn reload_failed(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(reload) = &mut self.pages.reload {
            reload.failed = true;
            reload._task = None;
        }
        self.pages.error = Some(error);
        cx.notify();
    }

    fn swap_in(
        &mut self,
        first: GitHistory,
        commits: Vec<GitCommit>,
        next: Option<GitHistoryCursor>,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.top_anchor();
        self.pages = Pages::reloaded(first, next);
        self.set_commits(commits);
        self.ask_authors(false, cx);
        if let Some(anchor) = anchor {
            self.keep_on_screen(anchor);
        }
        cx.notify();
    }

    fn top_anchor(&self) -> Option<Anchor> {
        let top = -self.scroll.0.borrow().base_handle.offset().y;
        if top <= px(0.) {
            return None;
        }
        let row = (top / px(GRAPH_ROW_PX)).floor() as usize;
        let within = top - px(GRAPH_ROW_PX) * row as f32;
        self.rows.get(row).map(|row| Anchor {
            sha: row.commit.sha.clone(),
            within,
        })
    }

    fn keep_on_screen(&self, anchor: Anchor) {
        let Some(index) = self
            .rows
            .iter()
            .position(|row| row.commit.sha == anchor.sha)
        else {
            return;
        };
        let handle = &self.scroll.0.borrow().base_handle;
        let offset = handle.offset();
        handle.set_offset(point(
            offset.x,
            -(px(GRAPH_ROW_PX) * index as f32 + anchor.within),
        ));
    }
}
