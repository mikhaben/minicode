use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{VisualTestContext, px, size};
use minicode_ui::a11y::{Control, Tree};
use minicode_ui::locator;
use serde_json::Value;

use crate::{WINDOW_HEIGHT, WINDOW_WIDTH};

const INVENTORY: &str = include_str!("../../../parity/a11y/inventory.json");
const KNOWN_GAPS: &str = include_str!("../../../parity/a11y/known-gaps.json");
const GAPS_PATH: &str = "desktop/parity/a11y/known-gaps.json";
const STAGE_LIMIT: Duration = Duration::from_secs(60);
const FRAME: Duration = Duration::from_millis(100);
const SERVER_TURN: Duration = Duration::from_millis(10);

pub struct Expected {
    pub controls: Vec<Control>,
    pub rings: Vec<(&'static str, Vec<Control>)>,
}

pub struct Report {
    state: String,
    missing: Vec<Control>,
    rings: Vec<(&'static str, String)>,
    found: Vec<Control>,
}

fn inventory() -> Value {
    serde_json::from_str(INVENTORY).expect("desktop/parity/a11y/inventory.json is JSON")
}

fn controls(list: &Value, what: &str) -> Vec<Control> {
    list.as_array()
        .unwrap_or_else(|| panic!("the inventory's {what} is a list"))
        .iter()
        .map(|control| {
            Control::new(
                control["role"].as_str().unwrap_or_default(),
                control["name"].as_str().unwrap_or_default(),
            )
        })
        .collect()
}

pub fn inventoried(app: &str) -> Vec<String> {
    inventory()["states"]
        .as_object()
        .expect("the inventory maps state ids to recordings")
        .iter()
        .filter(|(_, state)| state["app"] == app)
        .map(|(id, _)| id.clone())
        .collect()
}

pub fn expected(id: &str) -> Expected {
    let inventory = inventory();
    let state = &inventory["states"][id];
    assert!(
        state.is_object(),
        "desktop/parity/a11y/inventory.json has no state {id}"
    );
    let rings = if state["tabSkipped"].is_string() {
        Vec::new()
    } else {
        ["tab", "shiftTab"]
            .into_iter()
            .map(|key| (key, controls(&state[key], key)))
            .collect()
    };
    Expected {
        controls: controls(&state["controls"], "controls"),
        rings,
    }
}

pub fn native_roles(aria: &str) -> &'static [&'static str] {
    match aria {
        "button" => &["Button"],
        "checkbox" => &["CheckBox"],
        "combobox" => &["ComboBox", "EditableComboBox"],
        "link" => &["Link"],
        "listbox" => &["ListBox"],
        "menuitem" => &["MenuItem"],
        "menuitemcheckbox" => &["MenuItemCheckBox"],
        "menuitemradio" => &["MenuItemRadio"],
        "option" => &["ListBoxOption", "MenuListOption"],
        "radio" => &["RadioButton"],
        "searchbox" => &["SearchInput"],
        "slider" => &["Slider"],
        "spinbutton" => &["SpinButton"],
        "switch" => &["Switch"],
        "tab" => &["Tab"],
        "textbox" => &["TextInput", "MultilineTextInput"],
        other => {
            panic!("the inventory records role {other}, which has no AccessKit equivalent here")
        }
    }
}

const DAY_WORDS: [&str; 9] = [
    "Today",
    "Yesterday",
    "Mon",
    "Tue",
    "Wed",
    "Thu",
    "Fri",
    "Sat",
    "Sun",
];

fn clock_time(word: &str) -> bool {
    word.split_once(':').is_some_and(|(hours, minutes)| {
        (1..=2).contains(&hours.len())
            && minutes.len() == 2
            && hours
                .chars()
                .chain(minutes.chars())
                .all(|c| c.is_ascii_digit())
    })
}

pub fn mask_clock(name: &str) -> String {
    let words: Vec<&str> = name.split(' ').collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut index = 0;
    while index < words.len() {
        if clock_time(words[index])
            && words
                .get(index + 1)
                .is_some_and(|half| matches!(*half, "AM" | "PM"))
        {
            if kept.last().is_some_and(|day| DAY_WORDS.contains(day)) {
                kept.pop();
            }
            kept.push("<when>");
            index += 2;
        } else {
            kept.push(words[index]);
            index += 1;
        }
    }
    kept.join(" ")
}

fn same(expected: &Control, native: &Control) -> bool {
    expected.name == mask_clock(&native.name)
        && native_roles(&expected.role).contains(&native.role.as_str())
}

pub fn missing(expected: &[Control], found: &[Control]) -> Vec<Control> {
    let mut left: Vec<&Control> = found.iter().collect();
    expected
        .iter()
        .filter(
            |want| match left.iter().position(|native| same(want, native)) {
                Some(index) => {
                    left.swap_remove(index);
                    false
                }
                None => true,
            },
        )
        .cloned()
        .collect()
}

pub fn follows_ring(ring: &[Control], seen: &[Control]) -> bool {
    if ring.is_empty() || seen.len() != ring.len() {
        return ring.is_empty() && seen.is_empty();
    }
    (0..ring.len()).any(|start| {
        seen.iter()
            .enumerate()
            .all(|(step, native)| same(&ring[(start + step) % ring.len()], native))
    })
}

pub fn stage(cx: &mut VisualTestContext, staged: &Rc<Cell<bool>>, state: &str) {
    cx.simulate_resize(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)));
    let started = Instant::now();
    while !staged.get() {
        assert!(
            started.elapsed() < STAGE_LIMIT,
            "state {state} was not staged within {STAGE_LIMIT:?}; the last frame located {:?}",
            cx.read(|cx| locator::located(cx)
                .iter()
                .map(|located| located.label.clone())
                .collect::<Vec<_>>())
        );
        cx.update(|window, cx| {
            locator::begin_frame(cx);
            window.refresh();
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        std::thread::sleep(SERVER_TURN);
    }
}

pub fn tree(cx: &mut VisualTestContext) -> Tree {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    rendered_tree(cx)
}

fn rendered_tree(cx: &mut VisualTestContext) -> Tree {
    cx.update(|window, _| Tree::read(window))
        .expect("the window builds its accessibility tree once a reader connects")
}

fn walk(cx: &mut VisualTestContext, key: &str, initial: &Tree) -> Result<Vec<Control>, String> {
    let count = initial.tab_stop_count();
    if count == 0 {
        return Ok(Vec::new());
    }
    let measured = initial
        .measurements()
        .into_iter()
        .map(|row| (row.id.clone(), row))
        .collect::<std::collections::HashMap<_, _>>();
    let mut seen: Vec<(String, Control)> = Vec::new();
    for _ in 0..=count {
        cx.simulate_keystrokes(key);
        let current = rendered_tree(cx);
        let id = current.focused_id().ok_or_else(|| {
            format!("{key} focused no accessible control while collecting the full cycle")
        })?;
        let control = current
            .focused()
            .expect("a focused accessible node has a control");
        if !measured.contains_key(&id) {
            return Err(format!(
                "{key} reached {control:?} without initial bounds and clipping; restage the screen before collecting its cycle"
            ));
        }
        if let Some(start) = seen.iter().position(|(seen_id, _)| seen_id == &id) {
            return Ok(seen[start..]
                .iter()
                .filter(|(id, _)| measured[id].visible())
                .map(|(_, control)| control.clone())
                .collect());
        }
        seen.push((id, control));
    }
    Err(format!(
        "{key} did not close its cycle in {} visits for {count} initial tab stops; saw {seen:?}; restage the screen before collecting its cycle",
        count + 1
    ))
}

fn keystroke(ring: &str) -> &'static str {
    match ring {
        "tab" => "tab",
        "shiftTab" => "shift-tab",
        other => panic!("the inventory has no ring {other}"),
    }
}

pub fn report(state: &str, cx: &mut VisualTestContext) -> Report {
    let expected = expected(state);
    cx.simulate_a11y_activation();
    let initial = tree(cx);
    let found = initial.controls();
    let mut rings = Vec::new();
    for (key, ring) in &expected.rings {
        let seen = match walk(cx, keystroke(key), &initial) {
            Ok(seen) => seen,
            Err(error) => {
                rings.push((*key, error));
                continue;
            }
        };
        if !follows_ring(ring, &seen) {
            rings.push((
                *key,
                format!(
                    "{key} visits {:?}, React visits {:?}",
                    seen.iter()
                        .map(|control| format!("{} {:?}", control.role, control.name))
                        .collect::<Vec<_>>(),
                    ring.iter()
                        .map(|c| format!("{} {:?}", c.role, c.name))
                        .collect::<Vec<_>>()
                ),
            ));
        }
    }
    Report {
        state: state.to_owned(),
        missing: missing(&expected.controls, &found),
        rings,
        found,
    }
}

pub struct Gaps {
    pub controls: Vec<Control>,
    pub rings: Vec<String>,
}

fn listed(entry: &Value, state: &str, what: &str) -> Value {
    for field in ["reason", "owner"] {
        assert!(
            entry[field].as_str().is_some_and(|text| !text.is_empty()),
            "{GAPS_PATH}: {state} {what} needs a {field}"
        );
    }
    entry.clone()
}

fn gaps_file() -> Value {
    let file: Value = serde_json::from_str(KNOWN_GAPS).expect("known-gaps.json is JSON");
    assert_eq!(
        file["rev"],
        inventory()["rev"],
        "{GAPS_PATH} lists the gaps against the inventory's React revision"
    );
    file
}

pub fn known_gaps(state: &str) -> Gaps {
    known_gaps_in(&gaps_file(), state)
}

fn known_gaps_in(file: &Value, state: &str) -> Gaps {
    let entry = &file["states"][state];
    let controls = entry["controls"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|gap| {
            let gap = listed(gap, state, "control");
            Control::new(
                gap["role"].as_str().unwrap_or_default(),
                gap["name"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    let rings = ["tab", "shiftTab"]
        .into_iter()
        .filter(|key| !entry[*key].is_null())
        .map(|key| {
            listed(&entry[key], state, key);
            key.to_owned()
        })
        .collect();
    Gaps { controls, rings }
}

impl Report {
    pub fn problems(&self) -> Vec<String> {
        let state = &self.state;
        let mut problems: Vec<String> = self
            .missing
            .iter()
            .map(|control| format!("{state}: no {} named {:?}", control.role, control.name))
            .chain(
                self.rings
                    .iter()
                    .map(|(_, ring)| format!("{state}: {ring}")),
            )
            .collect();
        if !problems.is_empty() {
            problems.push(format!("{state}: the native tree holds {:?}", self.found));
        }
        problems
    }

    pub fn unknown_gaps(&self, gaps: &Gaps) -> Vec<String> {
        let state = &self.state;
        let mut left = gaps.controls.clone();
        let mut problems = Vec::new();
        for control in &self.missing {
            match left.iter().position(|gap| gap == control) {
                Some(index) => {
                    left.swap_remove(index);
                }
                None => problems.push(format!(
                    "{state}: missing and not in {GAPS_PATH}: {}",
                    serde_json::json!({ "role": control.role, "name": control.name })
                )),
            }
        }
        problems.extend(left.iter().map(|gap| {
            format!(
                "{state}: native now has {} {:?}; remove it from {GAPS_PATH}",
                gap.role, gap.name
            )
        }));
        for (key, ring) in &self.rings {
            if !gaps.rings.iter().any(|listed| listed == key) {
                problems.push(format!("{state}: not in {GAPS_PATH}: {ring}"));
            }
        }
        for key in &gaps.rings {
            if !self.rings.iter().any(|(differs, _)| differs == key) {
                problems.push(format!(
                    "{state}: {key} now follows React; remove it from {GAPS_PATH}"
                ));
            }
        }
        if !problems.is_empty() {
            problems.push(format!("{state}: the native tree holds {:?}", self.found));
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled,
        TestAppContext, Window, div,
    };

    struct RingFixture(FocusHandle);

    struct CountedRing {
        focus: FocusHandle,
        draws: Rc<Cell<usize>>,
    }

    impl Render for CountedRing {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.draws.set(self.draws.get() + 1);
            div()
                .track_focus(&self.focus)
                .on_key_down(minicode_ui::focus::traverse)
                .flex()
                .child(minicode_ui::Button::primary("a", "A"))
                .child(minicode_ui::Button::primary("b", "B"))
        }
    }

    #[gpui::test]
    fn recording_a_tab_cycle_does_not_redraw_the_frame_each_key_already_drew(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let draws = Rc::new(Cell::new(0));
        let counted = draws.clone();
        let (view, cx) = cx.add_window_view(|_, cx| CountedRing {
            focus: cx.focus_handle(),
            draws: counted,
        });
        cx.simulate_a11y_activation();
        cx.simulate_keystrokes("tab");
        let focus = view.read_with(cx, |view, _| view.focus.clone());
        cx.update(|window, cx| window.focus(&focus, cx));
        let before = draws.get();
        cx.simulate_keystrokes("tab tab tab");
        let input_draws = draws.get() - before;
        assert!(input_draws > 0);
        cx.update(|window, cx| window.focus(&focus, cx));
        let initial = tree(cx);
        let before = draws.get();
        assert_eq!(
            walk(cx, "tab", &initial).expect("a complete two-button cycle"),
            [c("Button", "A"), c("Button", "B")]
        );
        assert_eq!(
            draws.get() - before,
            input_draws,
            "recording the current frame must not add another render per key"
        );
    }

    impl Render for RingFixture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .track_focus(&self.0)
                .on_key_down(minicode_ui::focus::traverse)
                .flex()
                .child(
                    div().w(px(200.)).h(px(100.)).overflow_hidden().child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(100.))
                            .child(minicode_ui::Button::primary("visible-a", "A"))
                            .child(minicode_ui::Button::primary("initially-clipped", "Clipped")),
                    ),
                )
                .child(minicode_ui::Button::primary("visible-c", "C"))
                .child(minicode_ui::Button::primary("visible-extra", "Unexpected"))
        }
    }

    #[gpui::test]
    fn a_full_tab_cycle_excludes_initially_clipped_stops_but_keeps_visible_extras(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let (view, cx) = cx.add_window_view(|_, cx| RingFixture(cx.focus_handle()));
        cx.update(|window, cx| {
            let focus = view.read(cx).0.clone();
            window.focus(&focus, cx);
        });
        cx.simulate_a11y_activation();
        let initial = tree(cx);
        let names = walk(cx, "tab", &initial).expect("a full stable tab cycle");
        assert_eq!(
            names,
            [
                c("Button", "A"),
                c("Button", "C"),
                c("Button", "Unexpected")
            ]
        );
        assert!(
            !follows_ring(&[c("button", "A"), c("button", "C")], &names),
            "an unexpected visible stop still fails parity"
        );
        assert_eq!(
            walk(cx, "shift-tab", &initial).expect("a full reverse cycle"),
            [
                c("Button", "Unexpected"),
                c("Button", "C"),
                c("Button", "A")
            ]
        );
    }

    fn c(role: &str, name: &str) -> Control {
        Control::new(role, name)
    }

    #[test]
    fn a_control_counts_once_and_only_with_its_role_and_name() {
        let found = [c("Button", "Send"), c("TextInput", "Message")];
        assert!(missing(&[c("button", "Send"), c("textbox", "Message")], &found).is_empty());
        assert_eq!(
            missing(&[c("button", "Send"), c("button", "Send")], &found),
            [c("button", "Send")]
        );
        assert_eq!(missing(&[c("link", "Send")], &found), [c("link", "Send")]);
        assert_eq!(
            missing(&[c("button", "Post")], &found),
            [c("button", "Post")]
        );
    }

    fn report(missing: Vec<Control>, rings: Vec<&'static str>) -> Report {
        Report {
            state: "s".to_owned(),
            missing,
            rings: rings
                .into_iter()
                .map(|key| (key, format!("{key} differs")))
                .collect(),
            found: Vec::new(),
        }
    }

    #[test]
    fn a_known_gap_covers_its_control_once_and_a_closed_gap_must_leave_the_file() {
        let file = serde_json::json!({ "states": { "s": {
            "controls": [{ "role": "button", "name": "Archive", "reason": "feature not built", "owner": "unassigned" }],
            "tab": { "reason": "the archive buttons are tab stops", "owner": "unassigned" }
        } } });
        let gaps = known_gaps_in(&file, "s");
        assert!(
            report(vec![c("button", "Archive")], vec!["tab"])
                .unknown_gaps(&gaps)
                .is_empty()
        );
        let unlisted = report(
            vec![c("button", "Archive"), c("button", "Archive")],
            vec!["tab", "shiftTab"],
        )
        .unknown_gaps(&gaps);
        assert_eq!(unlisted.len(), 3, "{unlisted:?}");
        assert!(
            unlisted[2].contains("the native tree holds"),
            "{unlisted:?}"
        );
        assert!(
            unlisted[0].contains(r#""name":"Archive""#)
                && unlisted[0].contains(r#""role":"button""#),
            "{unlisted:?}"
        );
        assert!(unlisted[1].contains("shiftTab differs"), "{unlisted:?}");
        let closed = report(Vec::new(), Vec::new()).unknown_gaps(&gaps);
        assert_eq!(closed.len(), 3, "{closed:?}");
        assert!(closed[2].contains("the native tree holds"), "{closed:?}");
        assert!(closed[0].contains("remove it"), "{closed:?}");
        assert!(closed[1].contains("tab now follows React"), "{closed:?}");
    }

    #[test]
    fn a_clock_time_and_its_day_word_read_as_when_like_the_recorder() {
        assert_eq!(
            mask_clock("Mac mini Computer Minicode Today 12:51 AM"),
            "Mac mini Computer Minicode <when>"
        );
        assert_eq!(
            mask_clock("Chrome Browser Tue 8:51 PM"),
            "Chrome Browser <when>"
        );
        assert_eq!(
            mask_clock("Ran at 9:05 AM on Oct 30"),
            "Ran at <when> on Oct 30"
        );
        assert_eq!(mask_clock("Review 2 of 10:30"), "Review 2 of 10:30");
        assert_eq!(mask_clock("Today"), "Today");
    }

    #[test]
    fn known_gaps_name_only_inventoried_states() {
        let inventory = inventory();
        let file = gaps_file();
        let listed = file["states"]
            .as_object()
            .expect("known-gaps.json maps state ids");
        for state in listed.keys() {
            assert!(
                inventory["states"][state].is_object(),
                "{GAPS_PATH} lists {state}, which the inventory does not hold"
            );
            known_gaps(state);
        }
    }

    #[test]
    #[should_panic(expected = "needs a reason")]
    fn every_known_gap_gives_its_reason() {
        let file = serde_json::json!({ "states": { "s": {
            "controls": [{ "role": "button", "name": "Archive", "owner": "unassigned" }]
        } } });
        known_gaps_in(&file, "s");
    }

    #[test]
    fn the_tab_order_may_start_anywhere_on_the_ring_but_keeps_its_order() {
        let ring = [c("button", "A"), c("button", "B"), c("textbox", "C")];
        let native = |names: [&str; 3]| -> Vec<Control> {
            names
                .iter()
                .map(|name| c(if *name == "C" { "TextInput" } else { "Button" }, name))
                .collect()
        };
        assert!(follows_ring(&ring, &native(["B", "C", "A"])));
        assert!(!follows_ring(&ring, &native(["B", "A", "C"])));
        assert!(!follows_ring(&ring, &native(["A", "B", "C"])[..2]));
        assert!(follows_ring(&[], &[]));
    }
}
