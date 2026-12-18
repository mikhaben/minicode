import { existsSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { VIEWPORT, loadStates, withReactApps } from "../capture-baseline.mjs";

const here = dirname(fileURLToPath(import.meta.url));
export const INVENTORY_PATH = join(here, "inventory.json");
const PAGE_SCRIPT = join(here, "..", "harness", "page.js");
const STATE_TIMEOUT_MS = 15_000;
export const TAB_STOP_LIMIT = 200;
const FORWARD = "Alt+Tab";
const BACKWARD = "Alt+Shift+Tab";

export const CONTROL_ROLES = new Set([
  "button",
  "checkbox",
  "combobox",
  "link",
  "listbox",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "option",
  "radio",
  "searchbox",
  "slider",
  "spinbutton",
  "switch",
  "tab",
  "textbox",
]);

export const RULES = {
  controls: "only controls whose box shows inside the viewport and every clipping ancestor count, since a native list draws only its visible rows and a native screen reader reaches only what is drawn",
  tab: "a tab ring keeps only the stops that showed before the first Tab, for the same reason",
  names: "a clock time in a name, with the day word before it, reads as <when>, since the fixtures date things relative to now",
};

const DAY_WORDS = new Set(["Today", "Yesterday", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]);

export function maskClock(name) {
  const words = name.split(" ");
  const kept = [];
  for (let index = 0; index < words.length; index += 1) {
    if (/^\d{1,2}:\d{2}$/.test(words[index]) && /^[AP]M$/.test(words[index + 1] ?? "")) {
      if (DAY_WORDS.has(kept.at(-1))) kept.pop();
      kept.push("<when>");
      index += 1;
    } else {
      kept.push(words[index]);
    }
  }
  return kept.join(" ");
}

export const TAB_ORDER_SKIPPED = {
  "minicode-demo": "Tab reaches the terminal, which keeps Tab for the shell, so the ring is the terminal alone",
  "minicode-notices-stack": "Tab reaches the terminal, which keeps Tab for the shell, so the ring is the terminal alone",
  "minicode-overlay-model-picker": "Tab reaches the terminal, which keeps Tab for the shell, so the ring is the terminal alone",
  "minicode-overlay-slash-commands": "Tab accepts the highlighted command, which opens its dialog, so the ring belongs to that dialog",
};

const CONTROL_SELECTOR = "button, a[href], input, textarea, select, [contenteditable], [tabindex], [role]";

function compareControls(a, b) {
  return a.role.localeCompare(b.role) || a.name.localeCompare(b.name);
}

export function controlsOf(nodes) {
  const found = [];
  const walk = (node) => {
    if (typeof node !== "object" || node === null) return;
    if (CONTROL_ROLES.has(node.role)) found.push({ role: node.role, name: maskClock(node.name ?? "") });
    for (const child of node.children ?? []) walk(child);
  };
  for (const node of nodes) walk(node);
  return found.sort(compareControls);
}

export function ringOf(visits) {
  const seen = new Map();
  for (const [index, visit] of visits.entries()) {
    if (visit === null) continue;
    if (seen.has(visit.stop)) return visits.slice(seen.get(visit.stop), index).filter((shown) => shown?.visible).map(({ role, name }) => ({ role, name }));
    seen.set(visit.stop, index);
  }
  return null;
}

export function differences(expected, actual) {
  const problems = [];
  if (expected.rev !== actual.rev) problems.push(`revision: inventory ${expected.rev}, recorded ${actual.rev}`);
  if (JSON.stringify(expected.rules) !== JSON.stringify(RULES)) problems.push("rules: the inventory was recorded under other RULES; record it again with --write");
  const ids = new Set([...Object.keys(expected.states), ...Object.keys(actual.states)]);
  for (const id of [...ids].sort()) {
    const want = expected.states[id];
    const got = actual.states[id];
    if (!want || !got) {
      problems.push(`${id}: ${want ? "not recorded" : "recorded but not inventoried"}`);
      continue;
    }
    for (const key of ["controls", "tab", "shiftTab", "tabSkipped"]) {
      if (JSON.stringify(want[key]) !== JSON.stringify(got[key])) problems.push(`${id} ${key}: inventory ${JSON.stringify(want[key])}, recorded ${JSON.stringify(got[key])}`);
    }
  }
  return problems;
}

async function focusedStop(page) {
  const stop = await page.evaluate(() => {
    const element = document.activeElement;
    if (!element || element === document.body || element === document.documentElement) return null;
    if (!element.dataset.a11yStop) {
      globalThis.a11yStops = (globalThis.a11yStops ?? 0) + 1;
      element.dataset.a11yStop = String(globalThis.a11yStops);
    }
    return { stop: element.dataset.a11yStop, visible: element.dataset.a11yShown === "1" };
  });
  if (stop === null) return null;
  const [node] = await page.locator(`[data-a11y-stop="${stop.stop}"]`).ariaSnapshotJSON();
  return { ...stop, role: node?.role ?? "generic", name: maskClock(node?.name ?? "") };
}

async function markShown(page) {
  await page.evaluate((selector) => {
    const shown = (element) => {
      const box = element.getBoundingClientRect();
      let [left, top, right, bottom] = [Math.max(box.left, 0), Math.max(box.top, 0), Math.min(box.right, innerWidth), Math.min(box.bottom, innerHeight)];
      for (let parent = element.parentElement; parent; parent = parent.parentElement) {
        const style = getComputedStyle(parent);
        if (!/hidden|auto|scroll|clip/.test(`${style.overflowX} ${style.overflowY}`)) continue;
        const clip = parent.getBoundingClientRect();
        [left, top, right, bottom] = [Math.max(left, clip.left), Math.max(top, clip.top), Math.min(right, clip.right), Math.min(bottom, clip.bottom)];
      }
      return right > left && bottom > top;
    };
    const controls = [...document.querySelectorAll(selector)];
    const kept = new Set();
    for (const element of controls) {
      element.dataset.a11yShown = shown(element) ? "1" : "0";
      if (element.dataset.a11yShown === "0") continue;
      for (let around = element; around && !kept.has(around); around = around.parentElement) kept.add(around);
    }
    for (const element of controls) {
      if (kept.has(element) || element.hasAttribute("aria-hidden")) continue;
      element.setAttribute("aria-hidden", "true");
      element.dataset.a11yHid = "1";
    }
  }, CONTROL_SELECTOR);
}

async function unhide(page) {
  await page.evaluate(() => {
    for (const element of document.querySelectorAll("[data-a11y-hid]")) {
      element.removeAttribute("aria-hidden");
      delete element.dataset.a11yHid;
    }
  });
}

async function walkTabs(page, key) {
  const visits = [await focusedStop(page)];
  for (let press = 0; press < TAB_STOP_LIMIT; press += 1) {
    await page.keyboard.press(key);
    visits.push(await focusedStop(page));
    const ring = ringOf(visits);
    if (ring) return ring;
  }
  throw new Error(`${key} did not come back to a control within TAB_STOP_LIMIT (${TAB_STOP_LIMIT}) presses; raise it if the state really has more stops`);
}

async function recordState(browser, state, origin, pageScript) {
  const context = await browser.newContext({ viewport: { width: VIEWPORT[0], height: VIEWPORT[1] }, colorScheme: "dark", reducedMotion: "no-preference" });
  try {
    if (state.storage) await context.addInitScript((entries) => { for (const [key, value] of Object.entries(entries)) localStorage.setItem(key, value); }, state.storage);
    const page = await context.newPage();
    await page.goto(new URL(state.url, origin).href);
    const call = JSON.stringify({ id: state.id, actions: state.actions, expect: state.expect, timeoutMs: STATE_TIMEOUT_MS });
    await page.evaluate(`(async () => { ${pageScript}\nreturn await runState(${call}); })()`);
    await markShown(page);
    const controls = controlsOf(await page.locator("body").ariaSnapshotJSON());
    await unhide(page);
    const skipped = TAB_ORDER_SKIPPED[state.id];
    if (skipped) return { app: state.app, controls, tabSkipped: skipped };
    const tab = await walkTabs(page, FORWARD);
    const shiftTab = await walkTabs(page, BACKWARD);
    return { app: state.app, controls, tab, shiftTab };
  } finally {
    await context.close();
  }
}

export async function record({ rev, ids, log = console.log }) {
  const states = ids.map((id) => {
    const state = loadStates().find((candidate) => candidate.id === id);
    if (!state) throw new Error(`states.json has no state ${id}`);
    return state;
  });
  const apps = [...new Set(states.map((state) => state.app))];
  return await withReactApps({ rev, apps }, async ({ origins }) => {
    const pageScript = readFileSync(PAGE_SCRIPT, "utf8");
    const { webkit } = await import("playwright");
    const browser = await webkit.launch();
    try {
      const recorded = {};
      for (const state of states) {
        recorded[state.id] = await recordState(browser, state, origins[state.app], pageScript);
        log(`recorded ${state.id}: ${recorded[state.id].controls.length} controls, ${recorded[state.id].tab?.length ?? "skipped"} tab stops`);
      }
      return { rev, rules: RULES, states: recorded };
    } finally {
      await browser.close();
    }
  });
}

export function loadInventory(path = INVENTORY_PATH) {
  return existsSync(path) ? JSON.parse(readFileSync(path, "utf8")) : null;
}

export function sortedStates(states) {
  return Object.fromEntries(Object.keys(states).sort().map((id) => [id, states[id]]));
}

export function plan({ inventory, rev, states, write }) {
  if (!inventory && !(write && rev && states)) throw new Error("there is no inventory.json yet: record it with --write --rev <revision> --states <id,…>");
  const at = rev ?? inventory.rev;
  if (inventory && at !== inventory.rev && states) throw new Error(`recording at ${at} instead of the inventory's ${inventory.rev} records every inventoried state, so --states cannot narrow it`);
  if (inventory && write && JSON.stringify(inventory.rules) !== JSON.stringify(RULES) && states) throw new Error("the inventory was recorded under other RULES, so a write records every inventoried state and --states cannot narrow it");
  return { rev: at, ids: states ?? Object.keys(inventory.states) };
}

export function merged(inventory, recorded) {
  const kept = inventory && inventory.rev === recorded.rev && JSON.stringify(inventory.rules) === JSON.stringify(RULES) ? inventory.states : {};
  return { rev: recorded.rev, rules: RULES, states: sortedStates({ ...kept, ...recorded.states }) };
}

export function checked(inventory, recorded) {
  const listed = Object.fromEntries(Object.keys(recorded.states).map((id) => [id, inventory.states[id]]));
  return differences({ rev: inventory.rev, rules: inventory.rules, states: listed }, recorded);
}

async function main(argv) {
  const { values } = parseArgs({ args: argv, options: { check: { type: "boolean" }, write: { type: "boolean" }, rev: { type: "string" }, states: { type: "string" } } });
  if (Boolean(values.check) === Boolean(values.write)) throw new Error("usage: record.mjs --check | --write [--rev <revision>] [--states <id,…>]");
  const inventory = loadInventory();
  const states = values.states?.split(",").map((id) => id.trim()).filter(Boolean);
  const { rev, ids } = plan({ inventory, rev: values.rev, states, write: values.write });
  const recorded = await record({ rev, ids });
  if (values.write) {
    writeFileSync(INVENTORY_PATH, `${JSON.stringify(merged(inventory, recorded), null, 2)}\n`);
    console.log(`a11y inventory: wrote ${ids.length} states at ${rev}`);
    return;
  }
  const problems = checked(inventory, recorded);
  if (problems.length) {
    for (const problem of problems) console.error(problem);
    throw new Error(`${problems.length} differences between inventory.json and React at ${rev}`);
  }
  console.log(`a11y inventory: ${ids.length} states match React at ${rev}`);
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(`a11y record: ${error.message}`);
    process.exit(1);
  });
}
