use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub const MAX_VISIT_STACK: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabVisitHistory {
    pub back: Vec<String>,
    pub forward: Vec<String>,
    pub current: String,
}

impl TabVisitHistory {
    pub fn new(current: &str) -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
            current: current.to_owned(),
        }
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn record(&self, id: &str) -> Self {
        if self.current == id {
            return self.clone();
        }
        Self {
            back: push_visit(&self.back, &self.current),
            forward: Vec::new(),
            current: id.to_owned(),
        }
    }

    pub fn back(&self) -> Option<Self> {
        let (id, back) = self.back.split_last()?;
        let mut forward = vec![self.current.clone()];
        forward.extend(self.forward.iter().cloned());
        Some(Self {
            back: back.to_vec(),
            forward,
            current: id.clone(),
        })
    }

    pub fn forward(&self) -> Option<Self> {
        let (id, forward) = self.forward.split_first()?;
        Some(Self {
            back: push_visit(&self.back, &self.current),
            forward: forward.to_vec(),
            current: id.clone(),
        })
    }

    pub fn prune(&self, open_ids: &HashSet<&str>, active_id: &str) -> Self {
        let keep = |stack: &[String]| -> Vec<String> {
            stack
                .iter()
                .filter(|id| open_ids.contains(id.as_str()))
                .cloned()
                .collect()
        };
        let mut back = keep(&self.back);
        let mut forward = keep(&self.forward);
        let current = if open_ids.contains(self.current.as_str()) {
            self.current.clone()
        } else if open_ids.contains(active_id) {
            active_id.to_owned()
        } else {
            back.last()
                .or(forward.first())
                .cloned()
                .unwrap_or_else(|| active_id.to_owned())
        };
        while back.last() == Some(&current) {
            back.pop();
        }
        while forward.first() == Some(&current) {
            forward.remove(0);
        }
        Self {
            back,
            forward,
            current,
        }
    }
}

fn push_visit(stack: &[String], id: &str) -> Vec<String> {
    if stack.last().is_some_and(|last| last == id) {
        return stack.to_vec();
    }
    let mut next = stack.to_vec();
    next.push(id.to_owned());
    let excess = next.len().saturating_sub(MAX_VISIT_STACK);
    next.split_off(excess)
}

pub fn adjacent_item_id<'a>(
    ids: &'a [String],
    current: Option<&str>,
    delta: i32,
) -> Option<&'a str> {
    if ids.is_empty() {
        return None;
    }
    let index = current
        .filter(|current| !current.is_empty())
        .and_then(|current| ids.iter().position(|id| id == current));
    let Some(index) = index else {
        return if delta < 0 { ids.last() } else { ids.first() }.map(String::as_str);
    };
    let next = if delta < 0 {
        (index + ids.len() - 1) % ids.len()
    } else {
        (index + 1) % ids.len()
    };
    ids.get(next).map(String::as_str)
}

pub fn should_handle_list_navigation(
    blocked_target: bool,
    empty_composer_target: bool,
    surface_open: bool,
) -> bool {
    !surface_open && (!blocked_target || empty_composer_target)
}
