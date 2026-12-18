import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test, { before } from "node:test";
import { coreCallers, validate } from "./check-capabilities.mjs";
import { runGroup } from "./process-group.mjs";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const scanner = join(repository, "desktop/target/debug/minicode-capabilities");
const gate = join(repository, "desktop/scripts/check-capabilities.mjs");
const schema = () => ({
  methods: { "fixture.method": { attrs: { webview: true, remote: true, command: false } } },
  topics: { "fixture.topic": { attrs: { webview: true, remote: true, command: false } } },
  clientRequests: { "fixture.request": {} },
});
const protocol = `
pub struct FixtureMethod;
impl Method for FixtureMethod { const NAME: &'static str = "fixture.method"; const ATTRS: Attrs = Attrs::SHARED; }
pub struct FixtureTopic;
impl Topic for FixtureTopic { const NAME: &'static str = "fixture.topic"; const ATTRS: Attrs = Attrs::SHARED; }
pub struct FixtureRequest;
impl ClientRequestKind for FixtureRequest { const NAME: &'static str = "fixture.request"; }
`;
const imports = `use minicode_connection::machines::Machines; use minicode_protocol::{FixtureMethod, FixtureTopic, FixtureRequest};`;
const live = `fn main() { let on: Machines = Machines; on.request::<FixtureMethod>(); on.subscribe::<FixtureTopic>(); on.on_client_request::<FixtureRequest>(); }`;
const macro = `
macro_rules! account_method {
  ($marker:ident, $name:literal, $params:ty, $result:ty) => {
    pub struct $marker;
    impl Method for $marker {
      const NAME: &'static str = $name;
      const ATTRS: Attrs = Attrs::SHARED;
      type Params = $params;
      type Result = $result;
    }
  };
}
`;

before(async () => {
  const result = await runGroup("cargo", ["build", "--locked", "-p", "minicode-capabilities"], {
    cwd: join(repository, "desktop"), timeoutMs: 180_000,
  });
  assert.equal(result.code, 0, result.stderr);
});

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "capabilities-node-"));
  const write = (path, value) => {
    const target = join(root, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, value);
  };
  write("backend/server/schema/protocol.schema.json", JSON.stringify(schema()));
  write("backend/crates/core/protocol/src/lib.rs", protocol);
  write("desktop/apps/minicode/src/main.rs", `${imports}\n${live}`);
  write("desktop/apps/minibot/src/main.rs", "fn main() {}");
  write("desktop/crates/connection/Cargo.toml", '[package]\nname = "minicode-connection"');
  write("desktop/crates/connection/src/lib.rs", "pub mod machines;");
  write("desktop/crates/connection/src/machines.rs", "pub struct Machines;");
  write("desktop/scripts/capabilities-allowlist.json", '{"methods":{},"topics":{},"clientRequests":{}}');
  write("packages/core/src/index.ts", "export const fixture = true;");
  write("packages/client/src/index.ts", "export const fixture = true;");
  return { root, write, close: () => rmSync(root, { recursive: true, force: true }) };
}

async function run(world, label) {
  const out = join(world.root, "witnesses.json");
  const result = await runGroup(process.execPath, [gate, "--root", world.root, "--out", out, "--scanner", scanner], { timeoutMs: 30_000 });
  if (process.env.CAPABILITIES_EVIDENCE_DIR) {
    const destination = join(process.env.CAPABILITIES_EVIDENCE_DIR, label);
    mkdirSync(destination, { recursive: true });
    writeFileSync(join(destination, "result.json"), JSON.stringify(result, null, 2));
    if (result.code === 0) copyFileSync(out, join(destination, "witnesses.json"));
  }
  return result;
}

test("typed methods, topics and client-request handlers have source and function witnesses", async () => {
  const world = fixture();
  try {
    const result = await run(world, "live");
    assert.equal(result.code, 0, result.stderr);
    const witnesses = JSON.parse(readFileSync(join(world.root, "witnesses.json")));
    for (const kind of ["methods", "topics", "clientRequests"]) {
      assert.match(witnesses[kind][0].source, /^desktop\/apps\/minicode\/src\/main.rs:/);
      assert.equal(witnesses[kind][0].function, "minicode_native::main");
    }
  } finally { world.close(); }
});

test("uncalled, string-only, import-only and test-only references cannot cover any capability kind", async () => {
  for (const [kind, marker, method, name] of [
    ["methods", "FixtureMethod", "request", "fixture.method"],
    ["topics", "FixtureTopic", "subscribe", "fixture.topic"],
    ["clientRequests", "FixtureRequest", "on_client_request", "fixture.request"],
  ]) {
    const call = `on.${method}::<${marker}>();`;
    for (const [label, body] of Object.entries({
      uncalled: "",
      literal: `const MENTION: &str = "${name}";`,
      comment: `// on.${method}::<${marker}>();`,
      test: `#[cfg(test)] mod tests { use super::*; fn test_caller(on: &Machines) { ${call} } }`,
      testItem: `#[cfg(all(unix, test))] fn test_caller(on: &Machines) { ${call} }`,
      testFile: "",
      cfgFile: '#[path = "only_tests.rs"] mod only_tests;',
    })) {
      const world = fixture();
      try {
        world.write("desktop/apps/minicode/src/main.rs", `${imports}\n${live.replace(call, "")}\n${body}`);
        if (label === "testFile") {
          for (const directory of ["tests", "benches", "examples"]) world.write(`desktop/apps/minicode/${directory}/caller.rs`, `${imports} fn main() { let on = Machines; ${call} }`);
        }
        if (label === "cfgFile") world.write("desktop/apps/minicode/src/only_tests.rs", `#![cfg(test)] ${imports} fn test_caller(on: &Machines) { ${call} }`);
        const result = await run(world, `${kind}-${label}`);
        assert.equal(result.code, 1, result.stderr);
        assert.ok(result.stderr.includes(`${name}: no production caller`), result.stderr);
      } finally { world.close(); }
    }
  }
});

test("a multiline account macro and aliased marker reach a sink through a generic wrapper", async () => {
  const world = fixture();
  try {
    const inventory = schema();
    inventory.methods["fixture.called"] = { attrs: { webview: true, remote: true, command: false } };
    world.write("backend/server/schema/protocol.schema.json", JSON.stringify(inventory));
    world.write("backend/crates/core/protocol/src/lib.rs", `${protocol}\n${macro}\naccount_method!(\nFixtureCalled,\n"fixture.called",\nOption<(String, Vec<u8>)>,\nNoResult\n);`);
    world.write("desktop/apps/minicode/src/main.rs", `${imports}
      use minicode_protocol::FixtureCalled as Renamed;
      fn send<M: minicode_protocol::Method>(on: &Machines) { on.request::<M>(); }
      ${live.replace("on.request::<FixtureMethod>();", "on.request::<FixtureMethod>(); send::<Renamed>(&on);")}
    `);
    const result = await run(world, "macro-live-wrapper");
    assert.equal(result.code, 0, result.stderr);
    const witnesses = JSON.parse(readFileSync(join(world.root, "witnesses.json")));
    assert.ok(witnesses.methods.some(entry => entry.name === "fixture.called" && entry.function.endsWith("::main")));
    inventory.methods["fixture.unused"] = { attrs: { webview: true, remote: true, command: false } };
    world.write("backend/server/schema/protocol.schema.json", JSON.stringify(inventory));
    world.write("backend/crates/core/protocol/src/lib.rs", `${protocol}\n${macro}
      account_method!(FixtureCalled, "fixture.called", NoParams, NoResult);
      account_method!(FixtureUnused, "fixture.unused", NoParams, NoResult);
    `);
    const unused = await run(world, "macro-unused");
    assert.equal(unused.code, 1, unused.stderr);
    assert.match(unused.stderr, /fixture.unused: no production caller/);
  } finally { world.close(); }
});

test("unknown protocol macro shapes fail with a source locator", async () => {
  for (const invocation of [
    'account_method!(FixtureCalled, "fixture.called", NoParams);',
    "account_method!(FixtureCalled, NAME, NoParams, NoResult);",
    'new_method!(FixtureCalled, "fixture.called", NoParams, NoResult);',
  ]) {
    const world = fixture();
    try {
      world.write("backend/crates/core/protocol/src/lib.rs", `${protocol}\n${macro}\n${invocation}`);
      const result = await run(world, `unknown-macro-${invocation.split("!")[0]}-${invocation.includes("NAME")}`);
      assert.equal(result.code, 1);
      assert.match(result.stderr, /backend\/crates\/core\/protocol\/src\/lib.rs:\d+:/);
      assert.match(result.stderr, /account_method|new_method/);
    } finally { world.close(); }
  }
});

test("glob imports and re-exports resolve without recursively growing unrelated module paths", async () => {
  const world = fixture();
  try {
    world.write("backend/crates/core/protocol/src/lib.rs", "pub mod markers; pub use markers::*;");
    world.write("backend/crates/core/protocol/src/markers.rs", protocol);
    world.write("desktop/apps/minicode/src/lib.rs", "pub mod inner; pub use inner::*;");
    world.write("desktop/apps/minicode/src/inner.rs", "pub struct Local; pub fn wrapper<M>() {} ");
    world.write("desktop/apps/minicode/src/main.rs", `${imports}
      pub mod inner; use inner::*; mod calls;
      fn main() { calls::typed(); wrapper::<Local>(); }
    `);
    world.write("desktop/apps/minicode/src/calls.rs", `use super::*;
      pub fn typed() { let on = Machines; on.request::<FixtureMethod>(); on.subscribe::<FixtureTopic>(); on.on_client_request::<FixtureRequest>(); }
    `);
    const result = await run(world, "glob-reexports");
    assert.equal(result.code, 0, result.stderr);
    const witnesses = JSON.parse(readFileSync(join(world.root, "witnesses.json")));
    assert.ok(witnesses.methods.some(w => w.marker === "minicode_protocol::markers::FixtureMethod"));
  } finally { world.close(); }
});

test("a concrete protocol argument on an arbitrary generic wrapper is evidence", async () => {
  const world = fixture();
  try {
    world.write("desktop/apps/minicode/src/main.rs", `${imports}
      struct Other; impl Other { fn request<M>(&self) {} }
      ${live.replace("on.request::<FixtureMethod>();", "let other: Other = Other; other.request::<FixtureMethod>();")}
    `);
    const result = await run(world, "foreign-request");
    assert.equal(result.code, 0, result.stderr);
  } finally { world.close(); }
});

test("rustc rejects a private unused caller independently of the capability scan", async () => {
  const world = fixture();
  try {
    world.write("Cargo.toml", '[package]\nname = "capability-dead-code-fixture"\nversion = "0.1.0"\nedition = "2024"\n[workspace]\n');
    world.write("rust-toolchain.toml", readFileSync(join(repository, "desktop/rust-toolchain.toml"), "utf8"));
    const source = 'trait Method { const NAME: &\'static str; } struct FixtureMethod; impl Method for FixtureMethod { const NAME: &\'static str = "fixture.method"; } fn call<M: Method>() { let _ = M::NAME; } fn unused() { call::<FixtureMethod>(); } fn main() {}';
    world.write("src/main.rs", source);
    const clippy = () => runGroup("cargo", ["clippy", "--offline", "--", "-D", "warnings"], {
      cwd: world.root, env: { ...process.env, CARGO_TARGET_DIR: join(world.root, "target") }, timeoutMs: 30_000,
    });
    const red = await clippy();
    assert.notEqual(red.code, 0, red.stderr);
    assert.match(red.stderr, /function `unused` is never used/);
    if (process.env.CAPABILITIES_EVIDENCE_DIR) {
      const out = join(process.env.CAPABILITIES_EVIDENCE_DIR, "rustc-dead-code");
      mkdirSync(out, { recursive: true });
      writeFileSync(join(out, "red.json"), JSON.stringify(red, null, 2));
    }
    world.write("src/main.rs", source.replace("fn main() {}", "fn main() { unused(); }"));
    const green = await clippy();
    assert.equal(green.code, 0, green.stderr);
    if (process.env.CAPABILITIES_EVIDENCE_DIR) writeFileSync(join(process.env.CAPABILITIES_EVIDENCE_DIR, "rustc-dead-code/green.json"), JSON.stringify(green, null, 2));
  } finally { world.close(); }
});

test("an uncalled public library function counts under the accepted static coverage contract", async () => {
  const world = fixture();
  try {
    world.write("desktop/apps/minicode/src/main.rs", `${imports}\n${live.replace("on.request::<FixtureMethod>();", "")}`);
    world.write("desktop/apps/minicode/src/lib.rs", `${imports} pub fn uncalled(on: &Machines) { on.wrapper::<FixtureMethod>(); }`);
    const result = await run(world, "public-library-gap");
    assert.equal(result.code, 0, result.stderr);
  } finally { world.close(); }
});

test("allowlist names, reasons, categories and stale exceptions remain errors", () => {
  const capabilities = { methods: ["fixture.method"], topics: [], clientRequests: [] };
  const callers = { methods: [{ name: "fixture.method" }], topics: [], clientRequests: [] };
  assert.deepEqual(validate(capabilities, callers, {}), []);
  for (const [allowlist, expected] of [
    [{ methods: { unknown: "reason" } }, "unknown or non-webview"],
    [{ methods: { "fixture.method": "" } }, "reason is empty"],
    [{ methods: { "fixture.method": "reason" } }, "stale allowlist"],
    [{ extra: {} }, "unknown allowlist category"],
  ]) assert.ok(validate(capabilities, callers, allowlist).some(value => value.includes(expected)));
});

test("shared core retains typed HostDataSource callers without reading platform-native callers", () => {
  const world = fixture();
  try {
    world.write("packages/host/src/types.ts", "export interface HostDataSource { call(method: string): void } export declare const host: HostDataSource;");
    world.write("packages/core/src/index.ts", 'import {host} from "../../host/src/types"; function send(method: string) {host.call(method);} send("fixture.method");');
    world.write("packages/platform-native/src/caller.ts", 'import {host} from "../../host/src/types"; host.call("phone.only");');
    const callers = coreCallers(world.root);
    assert.deepEqual(callers.methods.map(entry => entry.name), ["fixture.method"]);
    assert.match(callers.methods[0].source, /^packages\/core\/src\/index.ts:/);
  } finally { world.close(); }
});
