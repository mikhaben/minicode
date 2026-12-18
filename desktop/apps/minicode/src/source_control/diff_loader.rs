use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, App, Context, Task, div, prelude::*, px};
use minicode_app_client::rules::diff::SystemClock;
use minicode_app_client::rules::diff::unified::{UNIFIED_CONTEXT_DEFAULT, build_unified_file};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::git::GitFileDiff;
use minicode_theme::Theme;
use minicode_ui::icon::{HugeIcon, Icon};

use crate::source_control::actions::NO_PROJECT;
use crate::source_control::changes::spinner;
use crate::source_control::working_tree_diff::{LoadedDiff, LoadedUnified};
use minicode_ui::type_scale::{PX_12, PX_13, TextStep, TypeScaled};

pub const CONCURRENT_READS: usize = 4;
const STATE_PAD: f32 = 24.;
const STATE_ICON: f32 = 20.;
const STATE_ICON_GAP: f32 = 12.;
const STATE_TITLE: TextStep = PX_13;
const STATE_DETAIL: TextStep = PX_12;
const STATE_DETAIL_GAP: f32 = 4.;
const SPINNER: f32 = 16.;

pub fn has_project(cwd: &str) -> bool {
    !cwd.is_empty() && cwd != "~"
}

pub fn unified(original: &str, current: &str) -> LoadedUnified {
    let built = build_unified_file(original, current, UNIFIED_CONTEXT_DEFAULT, &SystemClock);
    LoadedUnified {
        additions: built.additions as u64,
        deletions: built.deletions as u64,
        lines: Arc::new(built.lines),
        blocks: Arc::new(built.blocks),
    }
}

pub fn loaded_diff(read: Result<GitFileDiff, CommandError>) -> LoadedDiff {
    match read {
        Ok(read) => LoadedDiff {
            unified: (!read.binary && !read.too_large)
                .then(|| unified(&read.original, &read.current)),
            binary: read.binary,
            too_large: read.too_large,
            original: read.original,
            current: read.current,
            error: None,
        },
        Err(error) => LoadedDiff {
            binary: false,
            too_large: false,
            original: String::new(),
            current: String::new(),
            unified: None,
            error: Some(error.to_string()),
        },
    }
}

pub fn read_diff(
    request: Task<Result<GitFileDiff, CommandError>>,
    cx: &mut App,
) -> Task<LoadedDiff> {
    cx.spawn(async move |cx| {
        let read = request.await;
        cx.background_spawn(async move { loaded_diff(read) }).await
    })
}

pub type Read<K, R> = Rc<dyn Fn(&K, &mut App) -> Task<R>>;
pub type Land<V, K, R> = Rc<dyn Fn(&mut V, K, R, &mut Context<V>) -> bool>;

pub fn read_all<V: 'static, K: 'static, R: 'static>(
    queue: VecDeque<K>,
    read: Read<K, R>,
    land: Land<V, K, R>,
    cx: &mut Context<V>,
) -> Vec<Task<()>> {
    let queue = Rc::new(RefCell::new(queue));
    (0..CONCURRENT_READS)
        .map(|_| {
            let (queue, read, land) = (queue.clone(), read.clone(), land.clone());
            cx.spawn(async move |view, cx| {
                loop {
                    let Some(key) = queue.borrow_mut().pop_front() else {
                        return;
                    };
                    let reading = cx.update(|cx| read(&key, cx));
                    let read = reading.await;
                    let wanted = view
                        .update(cx, |view, cx| land(view, key, read, cx))
                        .unwrap_or(false);
                    if !wanted {
                        return;
                    }
                }
            })
        })
        .collect()
}

pub enum DiffState<'a> {
    NoProject,
    Failed { title: &'static str, error: &'a str },
    Loading { spinner: &'static str },
    Empty(&'static str),
}

pub fn diff_state(theme: &Theme, selector: Option<&'static str>, state: DiffState) -> AnyElement {
    let centered = div()
        .when_some(selector, |centered, selector| {
            centered.debug_selector(move || selector.to_owned())
        })
        .size_full()
        .flex()
        .items_center()
        .justify_center();
    let quiet = |centered: gpui::Div, text: &'static str| {
        centered
            .text_step(STATE_TITLE)
            .text_color(theme.text_tertiary)
            .child(text)
    };
    match state {
        DiffState::NoProject => quiet(centered, NO_PROJECT),
        DiffState::Empty(text) => quiet(centered, text),
        DiffState::Loading { spinner: id } => {
            centered.child(spinner(id, SPINNER, theme.text_faint))
        }
        DiffState::Failed { title, error } => centered.p(px(STATE_PAD)).child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .text_center()
                .child(div().mb(px(STATE_ICON_GAP)).child(Icon::new(
                    HugeIcon::AlertCircle,
                    px(STATE_ICON),
                    theme.failed,
                )))
                .child(
                    div()
                        .text_step(STATE_TITLE)
                        .text_color(theme.text)
                        .child(title),
                )
                .child(
                    div()
                        .mt(px(STATE_DETAIL_GAP))
                        .text_step(STATE_DETAIL)
                        .text_color(theme.text_tertiary)
                        .child(error.to_owned()),
                ),
        ),
    }
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext};

    use super::*;

    struct Landed {
        keys: Vec<u32>,
        wanted: bool,
    }

    #[gpui::test]
    fn every_queued_read_lands_until_the_view_stops_wanting_them(cx: &mut TestAppContext) {
        let view = cx.new(|_| Landed {
            keys: Vec::new(),
            wanted: true,
        });
        let read: Read<u32, u32> = Rc::new(|key, cx| {
            let key = *key;
            cx.spawn(async move |_| key * 10)
        });
        let land: Land<Landed, u32, u32> = Rc::new(|view, key, read, _| {
            assert_eq!(read, key * 10);
            view.keys.push(key);
            view.wanted
        });
        let workers = view.update(cx, |_, cx| {
            read_all((0..10).collect(), read.clone(), land.clone(), cx)
        });
        cx.run_until_parked();
        let mut keys = view.read_with(cx, |view, _| view.keys.clone());
        keys.sort();
        assert_eq!(keys, (0..10).collect::<Vec<_>>());
        assert_eq!(workers.len(), CONCURRENT_READS);
        view.update(cx, |view, _| {
            view.keys.clear();
            view.wanted = false;
        });
        let _stopped = view.update(cx, |_, cx| read_all((0..10).collect(), read, land, cx));
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |view, _| view.keys.len()),
            CONCURRENT_READS,
            "each worker lands one read, then stops"
        );
    }
}
