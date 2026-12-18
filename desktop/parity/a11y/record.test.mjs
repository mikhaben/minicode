import { strict as assert } from "node:assert";
import { test } from "node:test";

import { RULES, checked, controlsOf, maskClock, merged, plan, ringOf } from "./record.mjs";

const stop = (stop, role, name, visible = true) => ({ stop, role, name, visible });

test("controls are every control role in the snapshot, nested or not, sorted by role then name", () => {
  const snapshot = [
    { role: "main", children: [
      { role: "button", name: "Send" },
      { role: "text", text: "Hello" },
      { role: "group", children: [{ role: "textbox", name: "Message" }, { role: "button", name: "Attach" }] },
    ] },
    { role: "heading", name: "Settings" },
    { role: "button" },
  ];
  assert.deepEqual(controlsOf(snapshot), [
    { role: "button", name: "" },
    { role: "button", name: "Attach" },
    { role: "button", name: "Send" },
    { role: "textbox", name: "Message" },
  ]);
});

test("the tab ring starts at the first control that focus comes back to and skips the page itself", () => {
  const visits = [null, stop("1", "button", "A"), stop("2", "textbox", "B"), null, stop("1", "button", "A")];
  assert.deepEqual(ringOf(visits), [{ role: "button", name: "A" }, { role: "textbox", name: "B" }]);
  assert.equal(ringOf(visits.slice(0, 4)), null);
  assert.deepEqual(ringOf([stop("9", "button", "Start"), stop("1", "button", "A"), stop("2", "button", "B"), stop("1", "button", "A")]), [{ role: "button", name: "A" }, { role: "button", name: "B" }]);
});

test("the tab ring keeps only the stops that showed before the first Tab", () => {
  const visits = [stop("1", "button", "A"), stop("2", "option", "Row 40", false), stop("3", "button", "C"), stop("1", "button", "A")];
  assert.deepEqual(ringOf(visits), [{ role: "button", name: "A" }, { role: "button", name: "C" }]);
});

test("a check names each state whose controls or tab order changed and ignores states it did not record", () => {
  const state = { app: "minicode", controls: [{ role: "button", name: "Send" }], tab: [{ role: "button", name: "Send" }], shiftTab: [{ role: "button", name: "Send" }] };
  const inventory = { rev: "abc", rules: RULES, states: { one: state, two: state } };
  assert.deepEqual(checked(inventory, { rev: "abc", states: { one: state } }), []);
  const renamed = { ...state, controls: [{ role: "button", name: "Post" }] };
  const [problem, ...rest] = checked(inventory, { rev: "abc", states: { one: renamed } });
  assert.match(problem, /^one controls: inventory .*Send.*recorded .*Post/);
  assert.deepEqual(rest, []);
  assert.deepEqual(checked(inventory, { rev: "abc", states: { one: { ...state, tab: [] } } }).map((line) => line.split(":")[0]), ["one tab"]);
  assert.deepEqual(checked(inventory, { rev: "def", states: { three: state } }), ["revision: inventory abc, recorded def", "three: recorded but not inventoried"]);
  const skipped = { app: "minicode", controls: state.controls, tabSkipped: "the terminal keeps Tab" };
  assert.deepEqual(checked({ ...inventory, states: { one: skipped } }, { rev: "abc", states: { one: skipped } }), []);
  assert.deepEqual(checked({ ...inventory, states: { one: skipped } }, { rev: "abc", states: { one: state } }).map((line) => line.split(":")[0]), ["one tab", "one shiftTab", "one tabSkipped"]);
  assert.deepEqual(checked({ ...inventory, rules: { controls: "every control" } }, { rev: "abc", states: { one: state } }), ["rules: the inventory was recorded under other RULES; record it again with --write"]);
});

test("writing a few states keeps the rest of the inventory at the same revision and replaces it at a new one", () => {
  const old = { rev: "abc", rules: RULES, states: { b: { tab: [] }, a: { tab: [] } } };
  assert.deepEqual(Object.keys(merged(old, { rev: "abc", states: { c: { tab: [] } } }).states), ["a", "b", "c"]);
  assert.deepEqual(merged(old, { rev: "def", states: { c: { tab: [] } } }), { rev: "def", rules: RULES, states: { c: { tab: [] } } });
  assert.deepEqual(Object.keys(merged({ ...old, rules: undefined }, { rev: "abc", states: { c: { tab: [] } } }).states), ["c"]);
});

test("the first write needs a revision and states, and a new revision cannot be narrowed", () => {
  assert.throws(() => plan({ inventory: null, write: false }), /no inventory\.json yet/);
  assert.throws(() => plan({ inventory: null, write: true, rev: "abc" }), /no inventory\.json yet/);
  assert.deepEqual(plan({ inventory: null, write: true, rev: "abc", states: ["a"] }), { rev: "abc", ids: ["a"] });
  const inventory = { rev: "abc", rules: RULES, states: { a: {}, b: {} } };
  assert.deepEqual(plan({ inventory, write: false }), { rev: "abc", ids: ["a", "b"] });
  assert.deepEqual(plan({ inventory, states: ["a"], write: true }), { rev: "abc", ids: ["a"] });
  assert.throws(() => plan({ inventory: { ...inventory, rules: undefined }, states: ["a"], write: true }), /other RULES/);
  assert.throws(() => plan({ inventory, rev: "def", states: ["a"], write: true }), /cannot narrow/);
  assert.deepEqual(plan({ inventory, rev: "def", write: true }), { rev: "def", ids: ["a", "b"] });
});

test("a clock time and its day word read as <when>, and other numbers stay", () => {
  assert.equal(maskClock("Mac mini Computer Minicode Today 12:51 AM"), "Mac mini Computer Minicode <when>");
  assert.equal(maskClock("Chrome Browser Tue 8:51 PM"), "Chrome Browser <when>");
  assert.equal(maskClock("Ran at 9:05 AM on Oct 30"), "Ran at <when> on Oct 30");
  assert.equal(maskClock("Review 2 of 10:30"), "Review 2 of 10:30");
  assert.equal(maskClock("Today"), "Today");
});
