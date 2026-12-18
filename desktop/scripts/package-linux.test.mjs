import assert from "node:assert/strict";
import { test } from "node:test";
import { INSTALLS, packageLinux, plan } from "./package-linux.mjs";
import { nativeApp } from "./package-macos.mjs";

const planFor = async (arch, identity) => plan({
  arch,
  identity,
  target: await nativeApp("minicode", identity),
  revision: "66e32caf",
  out: "/tmp/out",
  run: 1,
});

test("every container step runs offline and mounts source inputs read-only", async () => {
  const { steps } = await planFor("arm64", "preview");
  const runs = steps.filter(step => step.args?.[0] === "run");
  assert.equal(runs.length, 1 + INSTALLS.length + 1);
  for (const step of runs) {
    assert.deepEqual(step.args.slice(step.args.indexOf("--network"), step.args.indexOf("--network") + 2), ["--network", "none"], step.say);
    assert.ok(step.deadline > 0 && step.container && step.args.includes(step.container), step.say);
    for (const mount of step.args.filter((_, index) => step.args[index - 1] === "-v")) {
      const [source, destination] = mount.split(":");
      if (["/work", "/scripts"].includes(destination)) assert.ok(mount.endsWith(":ro"), mount);
      else assert.ok(["/target", "/out"].includes(destination), `${source} is mounted writable at ${destination}`);
    }
  }
  const builds = steps.filter(step => step.args?.[0] === "build");
  assert.equal(builds.length, 1 + INSTALLS.length);
});

test("packages carry the identity's name and the architecture", async () => {
  assert.equal((await planFor("arm64", "preview")).base, "Minicode-Native-linux-arm64");
  assert.equal((await planFor("x64", "release")).base, "Minicode-linux-x64");
  const { steps } = await planFor("x64", "release");
  assert.ok(steps.every(step => !step.args || step.args.includes("linux/amd64")));
  assert.ok(steps.some(step => step.args?.includes("/usr/bin/minicode")));
});

test("an unknown architecture is refused before anything runs", async () => {
  await assert.rejects(packageLinux({ arch: "riscv64", identity: "preview", dry: true }), /--arch is arm64 or x64, not riscv64/);
});
