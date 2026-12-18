import assert from "node:assert/strict";
import { test } from "node:test";
import { INTEGRATIONS, ranOne, summary } from "./linux-runtime.mjs";

const passed = detail => ({ ok: true, detail });

test("the all-green line names every integration only when each passed", () => {
  const results = new Map(INTEGRATIONS.map(name => [name, passed("drew")]));
  assert.deepEqual(summary(results), { ok: true, line: "linux-runtime: ok (x11, wayland, ime, keyring, notify)" });
});

test("an integration that never ran fails by name instead of printing the all-green line", () => {
  const results = new Map(INTEGRATIONS.filter(name => name !== "ime").map(name => [name, passed("drew")]));
  assert.deepEqual(summary(results), { ok: false, line: "linux-runtime: failed (ime: did not run)" });
});

test("each failed integration carries its own reason", () => {
  const results = new Map(INTEGRATIONS.map(name => [name, passed("drew")]));
  results.set("wayland", { ok: false, detail: "weston: no Wayland socket within 60 s" });
  results.set("notify", { ok: false, detail: "dunst ended with exit 1 before org.freedesktop.Notifications on the session bus" });
  assert.equal(summary(results).line, "linux-runtime: failed (wayland: weston: no Wayland socket within 60 s; notify: dunst ended with exit 1 before org.freedesktop.Notifications on the session bus)");
});

test("a driver counts only when libtest ran exactly its one test and it passed", () => {
  assert.equal(ranOne("running 1 test\ntest x ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in 1.20s\n"), true);
  assert.equal(ranOne("running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s\n"), false);
  assert.equal(ranOne("running 1 test\ntest x ... ignored\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n"), false);
});
