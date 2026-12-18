import assert from "node:assert/strict";
import test from "node:test";
import { checkAlone, members } from "./check-alone.mjs";

test("members are the workspace's own packages, not its dependencies", () => {
  const metadata = {
    workspace_members: ["path+file:///n/crates/ui#minicode-ui@0.1.0", "path+file:///n/crates/syntax#minicode-syntax@0.1.0"],
    packages: [
      { id: "path+file:///n/crates/ui#minicode-ui@0.1.0", name: "minicode-ui" },
      { id: "registry+https://github.com/rust-lang/crates.io-index#serde@1.0.229", name: "serde" },
      { id: "path+file:///n/crates/syntax#minicode-syntax@0.1.0", name: "minicode-syntax" },
    ],
  };
  assert.deepEqual(members(metadata), ["minicode-syntax", "minicode-ui"]);
});

test("each crate is checked on its own and a failure keeps its first errors", () => {
  const calls = [];
  const run = (args) => {
    calls.push(args);
    return args.at(-1) === "minicode-vectors"
      ? { code: 101, stdout: "", stderr: "error[E0599]: no associated function named `colorWithSRGBRed_green_blue_alpha`\n  --> crates/platform/src/macos.rs:47:49\n   |\nwarning: unrelated\n" }
      : { code: 0, stdout: "", stderr: "" };
  };
  const results = checkAlone(["minicode-ui", "minicode-vectors"], run);
  assert.deepEqual(calls, [["check", "--locked", "--quiet", "-p", "minicode-ui"], ["check", "--locked", "--quiet", "-p", "minicode-vectors"]]);
  assert.deepEqual(results, [
    { name: "minicode-ui", ok: true, errors: [] },
    { name: "minicode-vectors", ok: false, errors: ["error[E0599]: no associated function named `colorWithSRGBRed_green_blue_alpha`", "  --> crates/platform/src/macos.rs:47:49"] },
  ]);
});

test("a failure with no error line still names the exit", () => {
  assert.deepEqual(checkAlone(["minicode-ui"], () => ({ code: 101, stdout: "", stderr: "killed\n" })), [{ name: "minicode-ui", ok: false, errors: ["cargo exited 101"] }]);
});
