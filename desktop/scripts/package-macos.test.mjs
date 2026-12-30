import assert from "node:assert/strict";
import { chmod, cp, mkdir, mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { DESKTOP_APPS } from "./app-identity.mjs";
import { assertNotices, backendRevision, bundlePath, demoReached, nativeApp, packageMacos, requirePayloadFrom } from "./package-macos.mjs";

const repo = join(dirname(fileURLToPath(import.meta.url)), "../..");

async function placeNotices(resources) {
  for (const notice of ["LICENSE", "THIRD_PARTY_NOTICES.md"]) {
    await mkdir(join(resources, "licenses"), { recursive: true });
    await cp(join(repo, notice), join(resources, "licenses", notice));
  }
}

test("each app and identity names its product, bundle id, executable and archive", async () => {
  const expected = {
    "minicode preview": ["Minicode Native", "com.minicode.desktop.native", "minicode-native", "Minicode-Native-darwin-arm64.zip"],
    "minicode release": ["Minicode", "com.minicode.desktop", "minicode", "Minicode-darwin-arm64.zip"],
    "minibot preview": ["Mini Native", "com.mikeben.minibot.desktop.native", "minibot-native", "MiniBot-Native-darwin-arm64.zip"],
    "minibot release": ["Mini", "com.mikeben.minibot.desktop", "minibot-desktop", "MiniBot-darwin-arm64.zip"],
  };
  for (const [key, values] of Object.entries(expected)) {
    const [app, identity] = key.split(" ");
    const target = await nativeApp(app, identity);
    assert.deepEqual([target.productName, target.bundleIdentifier, target.executable, target.archiveName], values, key);
    if (identity === "release") {
      const shared = DESKTOP_APPS[app];
      assert.deepEqual([shared.productName, shared.bundleIdentifier, shared.executable, shared.archiveName], values, key);
    }
  }
  await assert.rejects(nativeApp("monocode", "preview"));
  await assert.rejects(nativeApp("minicode", "stable"));
  assert.equal(bundlePath("/o", await nativeApp("minibot", "preview")), "/o/minibot-preview/bundle/macos/Mini Native.app");
});

const REVISION = "66e32caff0150cfea8dcfb6702d034e73bb94f91";
const backendGit = status => (_, args) => args[0] === "rev-parse" ? "false" : args[0] === "status" ? status : args[0] === "log" && args.at(-1) === "." ? REVISION : "unexpected";

test("the backend revision is backend/'s last commit, refused while backend/ has uncommitted changes", () => {
  assert.equal(backendRevision("/b", backendGit("")), REVISION);
  assert.throws(() => backendRevision("/b", backendGit(" M src/lib.rs")), /uncommitted/);
});

test("a payload built from another or a dirty revision is refused", async t => {
  const dir = await mkdtemp(join(tmpdir(), "native-payload-")); t.after(() => rm(dir, { recursive: true, force: true }));
  const stamp = (commit, dirty) => writeFile(join(dir, "version.json"), JSON.stringify({ buildId: "b", stamp: { committedAt: 1, commit, dirty } }));
  await stamp("aaaa", false);
  await requirePayloadFrom(dir, "aaaa");
  await assert.rejects(requirePayloadFrom(dir, "bbbb"), /not bbbb/);
  await stamp("aaaa", true);
  await assert.rejects(requirePayloadFrom(dir, "aaaa"), /uncommitted/);
});

test("a shallow local build packages two installing ad hoc apps from one stampless payload", async t => {
  const dir = await mkdtemp(join(tmpdir(), "local-package-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  let builds = 0;
  const packaged = [];
  const run = (_, args) => args[0] === "rev-parse" ? "true" : "";
  assert.equal(backendRevision("/b", run, { allowShallow: true }), undefined);
  assert.throws(() => backendRevision("/b", run), /complete Git history/);
  const result = await packageMacos({
    apps: ["minicode", "minibot"], identity: "release", backend: "/synthetic/backend", out: dir, run, signing: "",
    build: async ({ output, target, allAvailable }) => {
      builds++;
      assert.equal(target, "darwin-arm64");
      assert.equal(allAvailable, true, "a source install also carries the Linux daemons this Mac can build");
      await mkdir(join(output, "darwin-arm64"), { recursive: true });
      const manifest = { version: 1, files: {} };
      const hash = bytes => createHash("sha256").update(bytes).digest("hex");
      for (const [name, mode] of [["minicode-host", 0o700], ["Info.plist", 0o600], ["CodeResources", 0o600]]) {
        const bytes = Buffer.from(`synthetic ${name}`);
        await writeFile(join(output, "darwin-arm64", name), bytes, { mode });
        manifest.files[`darwin-arm64/${name}`] = { sha256: hash(bytes), size: bytes.length, mode };
      }
      const bytes = JSON.stringify(manifest);
      await writeFile(join(output, "manifest.json"), bytes);
      await writeFile(join(output, "version.json"), JSON.stringify({ buildId: hash(bytes), version: (await nativeApp("minicode", "release")).version }));
      return 0;
    },
    execute: async (program, args, options) => {
      if (program !== "cargo") return;
      assert.ok(!args.includes("--backend-rev"), args.join(" "));
      assert.equal(options.env.MINICODE_AD_HOC_WARNING_SHOWN, "1");
      const app = args[args.indexOf("--app") + 1];
      const target = await nativeApp(app, "release");
      packaged.push(app);
      await cp(join(dir, "host-payload"), join(bundlePath(dir, target), "Contents/Resources/host-payload"), { recursive: true });
      await placeNotices(join(bundlePath(dir, target), "Contents/Resources"));
    },
    codesign: args => ({ status: 0, stdout: args[0] === "--verify" ? "" : 'designated => cdhash H"synthetic"', stderr: "" }),
  });
  assert.equal(builds, 1);
  assert.deepEqual(packaged, ["minicode", "minibot"]);
  assert.equal(result.steps.filter(line => line === "Signed ad hoc: macOS will ask for this app's permissions again after each rebuild.").length, 1);
  await assert.rejects(requirePayloadFrom(join(dir, "host-payload"), REVISION), /no build stamp/);
});

test("a bundle must carry Minicode's license and the inventory, each byte for byte as in the source", async t => {
  const dir = await mkdtemp(join(tmpdir(), "notices-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await assert.rejects(assertNotices(dir), /ENOENT/);
  await placeNotices(dir);
  assert.equal(await assertNotices(dir), 2);
  await mkdir(join(dir, "licenses/desktop/crates/syntax"), { recursive: true });
  await cp(join(repo, "desktop/crates/syntax/grammars.NOTICE"), join(dir, "licenses/desktop/crates/syntax/grammars.NOTICE"));
  assert.equal(await assertNotices(dir), 3);
  await writeFile(join(dir, "licenses/desktop/crates/syntax/grammars.NOTICE"), "truncated");
  await assert.rejects(assertNotices(dir), /grammars.NOTICE differs from desktop\/crates\/syntax\/grammars.NOTICE/);
  await rm(join(dir, "licenses/desktop"), { recursive: true });
  await rm(join(dir, "licenses/LICENSE"));
  await assert.rejects(assertNotices(dir), /lacks LICENSE/);
});

test("a dry run prints every step for both apps and does nothing", async () => {
  const { steps, archives } = await packageMacos({
    apps: ["minicode", "minibot"], identity: "preview", backend: "/synthetic/backend", run: backendGit(""),
    out: "/synthetic/out", demo: true, dry: true, startMock: () => { throw new Error("a dry run starts nothing"); },
  });
  assert.deepEqual(archives, ["/synthetic/out/Minicode-Native-darwin-arm64.zip", "/synthetic/out/MiniBot-Native-darwin-arm64.zip"]);
  const text = steps.join("\n");
  for (const fragment of [
    `Require /synthetic/backend with no uncommitted changes; its last commit ${REVISION} is the backend revision`,
    `--app minicode --identity preview --target darwin-arm64 --backend-rev ${REVISION} --payload /synthetic/out/host-payload`,
    "ditto -c -k --keepParent /synthetic/out/minibot-preview/bundle/macos/Mini Native.app /synthetic/out/MiniBot-Native-darwin-arm64.zip",
    "capture minicode-demo within 30 s",
    "capture minibot-onboarding-agent within 30 s",
  ]) assert.ok(text.includes(fragment), fragment);
});

test("a prepared release payload cannot be packaged with ad hoc signing", async () => {
  for (const signing of ["", "-"]) {
    await assert.rejects(packageMacos({
      apps: ["minicode"], identity: "release", backend: "/synthetic/backend", run: backendGit(""),
      payload: "/synthetic/prepared", out: "/synthetic/out", dry: true, signing,
    }), /prepared payload requires MINICODE_CODESIGN_IDENTITY/);
  }
});

test("packaged startup evidence survives scratch cleanup and a failed rerun cannot reuse its capture", async t => {
  const root = await mkdtemp(join(tmpdir(), "packaged-evidence-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const target = await nativeApp("minicode", "release");
  const app = join(root, "Minicode.app");
  const binary = join(app, "Contents/MacOS/minicode");
  await mkdir(join(app, "Contents/MacOS"), { recursive: true });
  await writeFile(binary, '#!/usr/bin/env node\nconst fs = require("node:fs");const args = process.argv.slice(2);fs.writeFileSync(args[args.indexOf("--out") + 1], "synthetic capture");console.log(args[args.indexOf("--data-root") + 1]);\n');
  await chmod(binary, 0o755);
  let stopped = 0;
  const evidence = join(root, "demo/minicode");
  const options = { evidence, startMock: async () => ({ url: "ws://127.0.0.1:1/ws", ticket: "synthetic", stop: async () => { stopped++; } }) };
  const result = await demoReached(target, app, options);
  assert.equal(result.state, "minicode-demo");
  assert.equal(await readFile(join(evidence, "minicode-demo.png"), "utf8"), "synthetic capture");
  const data = (await readFile(join(evidence, "app.log"), "utf8")).trim();
  await assert.rejects(stat(data), { code: "ENOENT" });
  assert.equal(stopped, 1);
  await writeFile(binary, '#!/usr/bin/env node\nconsole.error("synthetic startup refusal");process.exit(1);\n');
  await assert.rejects(demoReached(target, app, options), /did not reach minicode-demo/);
  await assert.rejects(stat(join(evidence, "minicode-demo.png")), { code: "ENOENT" });
  assert.match(await readFile(join(evidence, "app.log"), "utf8"), /synthetic startup refusal/);
  assert.equal(stopped, 2);
});
