use std::collections::{BTreeMap, HashMap};

use gpui::Context;
use minicode_app_client::rules::navigator::PINNED_SECTION;
use minicode_app_client::rules::paths::path_key;
use serde::{Deserialize, Serialize};

use super::*;
use crate::device::{DeviceSettings, WriteFailure};
use crate::listing::Priorities;
use crate::rail::{Card, Section};
use crate::sessions::SessionList;
use minicode_app_client::rules::session_list::session_activity_at;

pub const SESSION_ORDER: &str = "minicode.sessionOrder";
const EVERY_PROJECT: &str = "*";

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Placement {
    sorts_at: f64,
    activity_at: i64,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct SessionOrder(BTreeMap<String, BTreeMap<String, Placement>>);

impl SessionOrder {
    pub fn load(settings: &DeviceSettings) -> Self {
        settings
            .get(SESSION_ORDER)
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, settings: &mut DeviceSettings) -> Result<(), WriteFailure> {
        let raw = serde_json::to_string(self).map_err(|error| {
            WriteFailure::other(format!("Saving session order failed: {error}"))
        })?;
        settings.set(SESSION_ORDER, &raw)
    }

    fn held(&self, scope: &str, card: &Card) -> Option<f64> {
        self.0
            .get(scope)?
            .get(&card.id)
            .filter(|placement| card.activity_at <= placement.activity_at)
            .map(|placement| placement.sorts_at)
    }

    fn apply(&self, sort: SessionSort, section: &str, cards: &mut [Card], bands: &Priorities) {
        if self.0.is_empty() {
            return;
        }
        let mut slots_by_band = BTreeMap::<(&str, u8), Vec<usize>>::new();
        for (index, card) in cards.iter().enumerate() {
            if let Some(scope) = order_scope(sort, section, card)
                && self.0.contains_key(scope)
                && let Some(&band) = bands.get(&card.id)
            {
                slots_by_band.entry((scope, band)).or_default().push(index);
            }
        }
        let bands = slots_by_band
            .into_iter()
            .map(|((scope, _), slots)| (scope.to_owned(), slots))
            .collect::<Vec<_>>();
        for (scope, slots) in bands {
            let mut moved = Vec::new();
            let mut rest = Vec::new();
            for &index in &slots {
                let card = cards[index].clone();
                match self.held(&scope, &card) {
                    Some(sorts_at) => moved.push((sorts_at, card)),
                    None => rest.push((card.order_at as f64, card)),
                }
            }
            if moved.is_empty() {
                continue;
            }
            moved.sort_by(|left, right| right.0.total_cmp(&left.0));
            let mut moved = moved.into_iter().peekable();
            let mut merged = Vec::with_capacity(slots.len());
            for (at, card) in rest {
                while let Some((_, held)) = moved.next_if(|(sorts_at, _)| *sorts_at > at) {
                    merged.push(held);
                }
                merged.push(card);
            }
            merged.extend(moved.map(|(_, card)| card));
            for (index, card) in slots.into_iter().zip(merged) {
                cards[index] = card;
            }
        }
    }

    fn place(
        &mut self,
        scope: &str,
        source: &Card,
        shown: &[String],
        order: &[String],
        sorts_at: impl Fn(&str) -> Option<f64>,
    ) -> bool {
        if order == shown || order.len() != shown.len() {
            return false;
        }
        let Some(at) = order.iter().position(|id| *id == source.id) else {
            return false;
        };
        let above = at.checked_sub(1).and_then(|index| sorts_at(&order[index]));
        let below = order.get(at + 1).and_then(|id| sorts_at(id));
        let sorts_at = match (above, below) {
            (Some(above), Some(below)) => (above + below) / 2.,
            (Some(above), None) => above - 1.,
            (None, Some(below)) => below + 1.,
            (None, None) => return false,
        };
        self.0.entry(scope.to_owned()).or_default().insert(
            source.id.clone(),
            Placement {
                sorts_at,
                activity_at: source.activity_at,
            },
        );
        true
    }

    fn prune(&mut self, sessions: &SessionList) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let live = sessions
            .projects()
            .iter()
            .flat_map(|project| {
                project
                    .rows
                    .iter()
                    .map(move |row| (row.id.as_str(), (project, session_activity_at(row))))
            })
            .collect::<HashMap<_, _>>();
        let before = self.0.clone();
        self.0.retain(|scope, placements| {
            let repository = serde_json::from_str::<Vec<String>>(scope)
                .is_ok_and(|key| key.len() == 2 && key[0] == "repository");
            let folder_scope = scope.strip_prefix("folder:");
            placements.retain(|id, placement| {
                let Some(&(project, activity_at)) = live.get(id.as_str()) else {
                    return false;
                };
                if activity_at > placement.activity_at {
                    return false;
                }
                let path = path_key(&project.cwd);
                match scope.as_str() {
                    PINNED_SECTION => project.pins.contains(id),
                    _ if folder_scope.is_some() => folder_scope
                        .and_then(|scope| scope.strip_prefix(path))
                        .and_then(|rest| rest.strip_prefix(':'))
                        .and_then(|id| project.folders.iter().find(|folder| folder.id == id))
                        .is_some_and(|folder| folder.session_ids.contains(id)),
                    _ => scope == EVERY_PROJECT || scope == path || repository,
                }
            });
            !placements.is_empty()
        });
        self.0 != before
    }
}

struct Slot {
    scope: String,
    card: Card,
}

pub(super) fn order_scope<'a>(
    sort: SessionSort,
    section: &'a str,
    card: &'a Card,
) -> Option<&'a str> {
    if section == PINNED_SECTION {
        return Some(PINNED_SECTION);
    }
    match sort {
        SessionSort::Project if section.starts_with("project:") || section == "flat" => Some(
            section
                .strip_prefix("project:")
                .filter(|key| key.starts_with("[\"repository\","))
                .unwrap_or_else(|| path_key(&card.cwd)),
        ),
        SessionSort::Priority if section.starts_with("folder:") => Some(section),
        SessionSort::Priority if section.starts_with("bucket:") && card.pinned => {
            Some(PINNED_SECTION)
        }
        SessionSort::Priority if section == "priority" || section.starts_with("bucket:") => {
            Some(EVERY_PROJECT)
        }
        _ => None,
    }
}

impl Workspace {
    pub(in crate::workspace) fn apply_session_order(
        &mut self,
        sections: &mut [Section],
        bands: Priorities,
        cx: &mut Context<Self>,
    ) {
        self.projects.session_bands = bands;
        if self.sessions.is_loaded()
            && self.load_failures.is_empty()
            && self.projects.session_order.prune(&self.sessions)
        {
            self.save_session_order(cx);
        }
        let sort = self.narrow.sort;
        for section in sections {
            self.projects.session_order.apply(
                sort,
                &section.key,
                &mut section.cards,
                &self.projects.session_bands,
            );
        }
    }

    fn session_slot(&self, id: &str) -> Option<Slot> {
        let sort = self.narrow.sort;
        self.rail_items
            .iter()
            .find_map(|item| match (&item.key, &item.item) {
                (RailKey::Session { section, .. }, Item::Session(card))
                    if card.id == id && self.projects.session_bands.contains_key(id) =>
                {
                    order_scope(sort, section, card).map(|scope| Slot {
                        scope: scope.to_owned(),
                        card: (**card).clone(),
                    })
                }
                _ => None,
            })
    }

    pub(super) fn reorder_band(
        &mut self,
        source: &str,
        shown: &[String],
        order: &[String],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut slot) = self.session_slot(source) else {
            return false;
        };
        if let Some(latest) = self.sessions.rows().find(|row| row.id == source) {
            slot.card.activity_at = slot.card.activity_at.max(session_activity_at(latest));
        }
        let cards = self
            .rail_items
            .iter()
            .filter_map(|item| match &item.item {
                Item::Session(card) if shown.contains(&card.id) => Some((card.id.as_str(), card)),
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        let order_now = &self.projects.session_order;
        let moment = |id: &str| {
            let card = cards.get(id)?;
            Some(
                order_now
                    .held(&slot.scope, card)
                    .unwrap_or(card.order_at as f64),
            )
        };
        let mut session_order = order_now.clone();
        if !session_order.place(&slot.scope, &slot.card, shown, order, moment) {
            return false;
        }
        self.projects.session_order = session_order;
        self.save_session_order(cx);
        self.refresh_rail(cx);
        true
    }

    fn save_session_order(&mut self, cx: &mut Context<Self>) {
        let saved = self.projects.session_order.save(&mut self.settings);
        self.device_saved(saved, cx);
    }
}
