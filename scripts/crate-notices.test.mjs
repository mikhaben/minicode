import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { CONFIG, FALLBACK, NOTICES, RELEASE_BUILDS, SUPPLEMENTS, SUPPLEMENT_SOURCES, TEMPLATE, cargoManifests, fallbackCrates, header, inputsDigest, loggedFallbacks, problems } from "./crate-notices.mjs";

const SEPARATOR = "=".repeat(80);
const MANIFESTS = [
  "backend/Cargo.toml",
  "backend/.cargo/config.toml",
  "backend/server/Cargo.toml",
  "backend/crates/core/kernel/Cargo.toml",
  "desktop/Cargo.toml",
  "desktop/apps/minicode/Cargo.toml",
  "desktop/apps/minibot/Cargo.toml",
  "desktop/vendor/gpui-pre/Cargo.toml",
];

function body(lines) {
  return lines.map(([license, crates, marker]) => `${SEPARATOR}\n${license}${marker ? ` ${FALLBACK}` : ""}\nUsed by:\n${crates.map(name => `- ${name}, source https://crates.io/crates/${name.replace(" ", "/")}`).join("\n")}\n\nlicense text\n`).join("\n");
}

function scratchRepo(t) {
  const root = mkdtempSync(join(tmpdir(), "crate-notices-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const file of [CONFIG, TEMPLATE, ...new Set(NOTICES.map(notice => notice.lock)), ...MANIFESTS, ...RELEASE_BUILDS, "desktop/target/release/build/out/Cargo.toml", "desktop/node_modules/pkg/Cargo.toml"]) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), `synthetic ${file}\n`);
  }
  mkdirSync(join(root, SUPPLEMENTS), { recursive: true });
  writeFileSync(join(root, SUPPLEMENTS, "upstream-LICENSE"), "synthetic upstream license\n");
  writeFileSync(join(root, SUPPLEMENTS, SUPPLEMENT_SOURCES), JSON.stringify({ "upstream-LICENSE": "https://github.com/synthetic/upstream/blob/0000000000000000000000000000000000000000/LICENSE" }));
  for (const notice of NOTICES) {
    mkdirSync(dirname(join(root, notice.output)), { recursive: true });
    writeFileSync(join(root, notice.output), header(notice, inputsDigest(notice, root)) + body([["MIT License", ["synthetic-crate 1.0.0"]]]));
  }
  return root;
}

test("the committed crate notices match their inputs and carry each crate's own license text", () => {
  assert.deepEqual(problems(), []);
});

test("a canonical-text fallback names every crate that ships no license file", () => {
  const text = body([
    ["MIT License", ["has-file 1.0.0"]],
    ["MIT License", ["no-file 0.2.0", "other-no-file 3.1.4"], true],
    ["Apache License 2.0", ["also-no-file 1.0.0"], true],
  ]);
  assert.deepEqual(fallbackCrates(text), ["no-file 0.2.0", "other-no-file 3.1.4", "also-no-file 1.0.0"]);
  assert.deepEqual(fallbackCrates(body([["MIT License", ["has-file 1.0.0"]]])), []);
});

test("cargo-about's debug log names each crate whose license text it replaced with its own", () => {
  const log = [
    "[DEBUG] unable to find text for license 'MIT' for crate 'no-file 0.2.0', falling back to canonical text",
    "[DEBUG] found license text for crate 'has-file 1.0.0'",
    "[DEBUG] unable to find text for license 'MPL-2.0' for crate 'mpl-crate 0.5.5', falling back to canonical text",
  ].join("\n");
  assert.deepEqual(loggedFallbacks(log), ["no-file 0.2.0", "mpl-crate 0.5.5"]);
});

test("generated notices with fresh inputs pass", t => {
  assert.deepEqual(problems(scratchRepo(t)), []);
});

test("a changed lockfile, config or template makes every notice built from it stale", t => {
  for (const [changed, affected] of [["desktop/Cargo.lock", 2], ["backend/Cargo.lock", 1], [CONFIG, 3], [TEMPLATE, 3], [`${SUPPLEMENTS}/upstream-LICENSE`, 3]]) {
    const root = scratchRepo(t);
    writeFileSync(join(root, changed), "changed\n");
    const found = problems(root);
    assert.equal(found.length, affected, `${changed}: ${found.join("\n")}`);
    for (const problem of found) assert.match(problem, /is stale .*regenerate it with cargo install cargo-about --locked --version 0\.9\.3/);
  }
});

test("the digest covers workspace and path-dependency manifests, not build output", t => {
  const root = scratchRepo(t);
  assert.deepEqual(cargoManifests(["backend"], root), MANIFESTS.filter(file => file.startsWith("backend/")).sort());
  assert.deepEqual(cargoManifests(["desktop", "backend"], root), [...MANIFESTS].sort());
});

test("a feature change in a member manifest makes its notices stale even when the lockfile is unchanged", t => {
  for (const [changed, affected] of [
    ["backend/crates/core/kernel/Cargo.toml", 3],
    ["backend/Cargo.toml", 3],
    ["desktop/apps/minibot/Cargo.toml", 2],
    ["desktop/vendor/gpui-pre/Cargo.toml", 2],
    ["desktop/target/release/build/out/Cargo.toml", 0],
  ]) {
    const root = scratchRepo(t);
    writeFileSync(join(root, changed), '[features]\ndefault = ["optional-dependency"]\n');
    const found = problems(root);
    assert.equal(found.length, affected, `${changed}: ${found.join("\n")}`);
    for (const problem of found) assert.match(problem, /is stale for .*Cargo manifests/);
  }
});

test("a release build that selects Cargo features is refused until the notices use the same selection", t => {
  for (const file of RELEASE_BUILDS) {
    const root = scratchRepo(t);
    writeFileSync(join(root, file), 'command.args(["build", "--release", "--features", "extra"]);\n');
    assert.deepEqual(problems(root), [`${file} selects Cargo features for a release build, but the crate notices are generated for default features; pass the same selection to cargo about generate in scripts/crate-notices.mjs`]);
  }
});

test("a missing notice and a shipped fallback are both refused", t => {
  const root = scratchRepo(t);
  const [first, second] = NOTICES;
  rmSync(join(root, first.output));
  writeFileSync(join(root, second.output), header(second, inputsDigest(second, root)) + body([["MIT License", ["no-file 0.2.0"], true]]));
  assert.deepEqual(problems(root), [
    `${first.output} is missing; generate it with cargo install cargo-about --locked --version 0.9.3 --features cli --root <scratch folder>, then PATH=<scratch folder>/bin:$PATH node scripts/crate-notices.mjs`,
    `cargo-about used its own SPDX text for no-file 0.2.0, which drops the copyright line of the crate's license; clarify each in ${CONFIG} with the upstream file and its checksum`,
  ]);
});

test("every committed upstream license copy cites its source, and every cited copy exists", t => {
  const root = scratchRepo(t);
  writeFileSync(join(root, SUPPLEMENTS, "uncited-LICENSE"), "synthetic\n");
  writeFileSync(join(root, SUPPLEMENTS, SUPPLEMENT_SOURCES), JSON.stringify({ "upstream-LICENSE": "https://github.com/synthetic/upstream/blob/0/LICENSE", "missing-LICENSE": "https://github.com/synthetic/missing/blob/0/LICENSE" }));
  const found = problems(root).filter(problem => !problem.includes(" is stale "));
  assert.deepEqual(found, [
    `${SUPPLEMENTS}/uncited-LICENSE has no upstream locator in ${SUPPLEMENT_SOURCES}`,
    `${SUPPLEMENTS}/${SUPPLEMENT_SOURCES} cites missing-LICENSE, which is missing`,
  ]);
});
