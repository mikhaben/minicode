use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use gpui::{App, Global};

#[derive(Default)]
struct Configurations(HashMap<String, u64>);

impl Global for Configurations {}

pub(crate) fn configured(machine: &str, cx: &mut App) {
    *cx.default_global::<Configurations>()
        .0
        .entry(machine.to_owned())
        .or_default() += 1;
}

pub(crate) fn key(
    machine: &str,
    item: &minicode_connection::minicode_protocol::inbox::InboxItem,
    cx: &App,
) -> String {
    let generation = if item.provider.as_str() == "gitlab" {
        cx.try_global::<Configurations>()
            .and_then(|value| value.0.get(machine))
            .copied()
            .unwrap_or(0)
    } else {
        0
    };
    format!(
        "{generation}:{}",
        minicode_app_client::rules::inbox::item_key(item)
    )
}

const LIMIT: usize = 8;

pub(super) struct ReadCache<T>(VecDeque<(String, T, Instant)>);

impl<T> Default for ReadCache<T> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<T: Clone> ReadCache<T> {
    pub fn recall(&mut self, key: &str) -> Option<T> {
        let index = self.0.iter().position(|entry| entry.0 == key)?;
        let entry = self.0.remove(index)?;
        let value = entry.1.clone();
        self.0.push_back(entry);
        Some(value)
    }

    pub fn fresh(&self, key: &str) -> bool {
        self.0
            .iter()
            .any(|entry| entry.0 == key && entry.2.elapsed() < super::state::LIST_FRESH)
    }

    pub fn remember(&mut self, key: String, value: T) {
        self.0.retain(|entry| entry.0 != key);
        self.0.push_back((key, value, Instant::now()));
        while self.0.len() > LIMIT {
            self.0.pop_front();
        }
    }
}
