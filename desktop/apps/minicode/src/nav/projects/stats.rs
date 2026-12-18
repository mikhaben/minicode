use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{Context, IntoElement, canvas, prelude::*, px};

use crate::workspace::Workspace;

#[derive(Clone, Default)]
pub(super) struct Visible(Rc<RefCell<HashSet<String>>>);

impl Visible {
    pub fn probe(&self, path: String) -> impl IntoElement + use<> {
        let paths = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let visible = bounds.intersect(&window.content_mask().bounds);
                if visible.size.width > px(0.) && visible.size.height > px(0.) {
                    paths.borrow_mut().insert(path);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    pub fn commit(&self, cx: &Context<Workspace>) -> impl IntoElement + use<> {
        self.commit_with(cx, |workspace, paths, cx| {
            workspace.follow_project_diff_stats(paths, cx)
        })
    }

    fn commit_with<T: 'static, F: FnOnce(&mut T, HashSet<String>, &mut Context<T>) + 'static>(
        &self,
        cx: &Context<T>,
        follow: F,
    ) -> impl IntoElement + use<T, F> {
        let paths = self.0.clone();
        let workspace = cx.entity().downgrade();
        canvas(
            move |_, window, cx| {
                let paths = paths.take();
                let followed = window
                    .use_keyed_state("project-diff-visible", cx, |_, _| HashSet::<String>::new());
                if followed.read(cx) == &paths {
                    return;
                }
                followed.update(cx, |followed, _| *followed = paths.clone());
                cx.defer(move |cx| {
                    let _ = workspace.update(cx, |workspace, cx| follow(workspace, paths, cx));
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Render, Window, div};

    struct Rail {
        paths: Vec<String>,
        followed: Vec<HashSet<String>>,
    }

    impl Render for Rail {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let visible = Visible::default();
            div()
                .size_full()
                .children(self.paths.iter().map(|path| visible.probe(path.clone())))
                .child(visible.commit_with(cx, |rail, paths, _| rail.followed.push(paths)))
        }
    }

    #[gpui::test]
    fn unchanged_visible_projects_do_not_refollow_diff_stats(cx: &mut gpui::TestAppContext) {
        let (rail, cx) = cx.add_window_view(|_, _| Rail {
            paths: vec!["/synthetic/a".into()],
            followed: Vec::new(),
        });
        cx.run_until_parked();
        for _ in 0..3 {
            rail.update(cx, |_, cx| cx.notify());
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
        rail.read_with(cx, |rail, _| {
            assert_eq!(rail.followed, vec![HashSet::from(["/synthetic/a".into()])])
        });
        for paths in [vec!["/synthetic/b".into()], vec![]] {
            rail.update(cx, |rail, cx| {
                rail.paths = paths;
                cx.notify();
            });
            cx.run_until_parked();
        }
        rail.read_with(cx, |rail, _| {
            assert_eq!(
                rail.followed,
                vec![
                    HashSet::from(["/synthetic/a".into()]),
                    HashSet::from(["/synthetic/b".into()]),
                    HashSet::new(),
                ]
            )
        });
    }
}
