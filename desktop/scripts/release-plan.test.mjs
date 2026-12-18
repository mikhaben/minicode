import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmod, cp, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { DAEMON_ASSETS, DESKTOP_ASSETS, releasePlan, validateReleaseAssets, validateReleasePlan, validateReleaseVersion } from "./release-plan.mjs";
import { backendRevision, bundlePath, packageMacos } from "./package-macos.mjs";
import { packageLinux } from "./package-linux.mjs";
import { assertPayloadMatches, releaseRepository, targetFiles, unpackPayload } from "./payload.mjs";
import { readAppDescriptor } from "./app-identity.mjs";
import { buildPayload } from "./build-payload.mjs";

const repository = fileURLToPath(new URL("../../", import.meta.url));

async function placeNotices(resources) {
  await mkdir(join(resources, "licenses"), { recursive: true });
  for (const notice of ["LICENSE", "THIRD_PARTY_NOTICES.md"]) await cp(join(repository, notice), join(resources, "licenses", notice));
}
const sha = bytes => createHash("sha256").update(bytes).digest("hex");
const REVISION = "a".repeat(40);
const runGit = (_, args) => args[0] === "rev-parse" ? "false" : args[0] === "status" ? "" : REVISION;
const codesign = args => ({ status: 0, stdout: "", stderr: args[0] === "--verify" ? "" : `designated => identifier "com.minicode.desktop" and anchor apple generic and certificate leaf[subject.OU] = "TEST-TEAM"` });

async function scratch(t) {
  const root = await mkdtemp(join(tmpdir(), "native-release-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  return root;
}

async function assets(root) {
  await mkdir(root, { recursive: true });
  const files = {};
  for (const target of ["darwin-arm64", "linux-x64", "linux-arm64"]) {
    for (const [file, mode] of targetFiles(target)) {
      const bytes = `daemon job ${target} ${file}`;
      files[`${target}/${file}`] = { sha256: sha(bytes), size: Buffer.byteLength(bytes), mode };
      await writeFile(join(root, `${file}-${target}`), bytes);
    }
  }
  const manifest = JSON.stringify({ version: 1, files });
  await writeFile(join(root, "manifest.json"), manifest);
  await writeFile(join(root, "version.json"), JSON.stringify({ version: readAppDescriptor("minicode").version, buildId: sha(manifest), stamp: { commit: REVISION, dirty: false } }));
}

test("the complete release has two Mac archives, six Linux packages and nine daemon assets", () => {
  const jobs = validateReleasePlan(releasePlan());
  assert.equal(jobs.flatMap(job => job.assets).length, 17);
  for (const defect of [
    jobs => jobs.find(job => job.target === "linux-arm64").assets.pop(),
    jobs => { jobs.find(job => job.app === "minibot").assets[0] = "Mini-darwin-arm64.zip"; },
    jobs => { jobs.find(job => job.job === "macos").command = ["pnpm", "tauri", "build"]; },
  ]) {
    const broken = structuredClone(jobs);
    defect(broken);
    assert.throws(() => validateReleasePlan(broken), /release matrix|release command/);
  }
});

test("publication refuses a missing package before writing checksums", async t => {
  const root = await scratch(t);
  const sources = await scratch(t);
  const notices = { LICENSE: join(sources, "LICENSE"), "crates.NOTICE": join(sources, "crates.NOTICE") };
  for (const [name, source] of Object.entries(notices)) await writeFile(source, name);
  for (const name of [...DAEMON_ASSETS, ...DESKTOP_ASSETS]) await writeFile(join(root, name), name);
  const sums = await validateReleaseAssets(root, notices);
  assert.equal(sums.trim().split("\n").length, 17);
  assert.ok(sums.includes(`${sha("MiniBot-darwin-arm64.zip")}  MiniBot-darwin-arm64.zip`));
  assert.ok(sums.includes(`${sha("LICENSE")}  LICENSE`));
  assert.ok(sums.includes(`${sha("crates.NOTICE")}  crates.NOTICE`));
  await rm(join(root, "Minicode-linux-arm64.rpm"));
  await assert.rejects(validateReleaseAssets(root, notices), /Minicode-linux-arm64.rpm/);
  await writeFile(join(root, "Minicode-linux-arm64.rpm"), "Minicode-linux-arm64.rpm");
  for (const name of Object.keys(notices)) {
    await writeFile(join(root, name), `another ${name}`);
    await assert.rejects(validateReleaseAssets(root, notices), new RegExp(`${name.replace(".", "\\.")} differs from .*this release's notices`));
    await writeFile(join(root, name), name);
  }
  assert.ok(!(await readdir(root)).includes("SHA256SUMS"));
});

test("release versions must match both descriptors, while build-only dispatch permits matching dev versions", async t => {
  const root = await scratch(t);
  await writeFile(join(root, "version.json"), JSON.stringify({ version: "0.1.0" }));
  const releaseDescriptors = [{ displayName: "Minicode", version: "0.1.0" }, { displayName: "Mini", version: "0.1.0" }];
  await validateReleaseVersion(root, { tag: "v0.1.0", descriptors: releaseDescriptors });
  await assert.rejects(validateReleaseVersion(root, { tag: "v0.2.0", descriptors: releaseDescriptors }), /Release tag/);
  await assert.rejects(validateReleaseVersion(root, { descriptors: [{ displayName: "Mini", version: "0.2.0" }] }), /expected payload 0.1.0, actual 0.2.0/);
  await writeFile(join(root, "version.json"), JSON.stringify({ version: "0.2.0-dev" }));
  const descriptors = [{ displayName: "Minicode", version: "0.2.0-dev" }, { displayName: "Mini", version: "0.2.0-dev" }];
  await validateReleaseVersion(root, { descriptors });
  await assert.rejects(validateReleaseVersion(root, { descriptors, tag: "v0.2.0-dev" }), /development suffix/);
});

test("backend provenance survives desktop-only commits and refuses a depth-one checkout", async t => {
  const root = await scratch(t);
  const git = (...args) => execFileSync("git", ["-C", root, ...args], { encoding: "utf8", timeout: 10_000, env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1", GIT_AUTHOR_NAME: "Test", GIT_AUTHOR_EMAIL: "test@example.invalid", GIT_COMMITTER_NAME: "Test", GIT_COMMITTER_EMAIL: "test@example.invalid" } }).trim();
  git("init", "-q");
  await mkdir(join(root, "backend"));
  await mkdir(join(root, "desktop"));
  await writeFile(join(root, "backend/source"), "B");
  git("add", "."); git("commit", "-qm", "B");
  const expected = git("rev-parse", "HEAD");
  for (const text of ["C", "D"]) {
    await writeFile(join(root, "desktop/source"), text);
    git("add", "."); git("commit", "-qm", text);
    assert.notEqual(git("rev-parse", "HEAD"), expected);
    assert.equal(backendRevision(join(root, "backend")), expected);
  }
  git("clone", "-q", "--depth", "1", `file://${root}`, join(root, "shallow"));
  assert.throws(() => backendRevision(join(root, "shallow/backend")), /complete Git history/);
  await writeFile(join(root, "backend/source"), "dirty");
  assert.throws(() => backendRevision(join(root, "backend")), /uncommitted changes/);
});

test("unpacking stages one target without changing the daemon artifact's metadata", async t => {
  const root = await scratch(t);
  const input = join(root, "assets");
  await assets(input);
  for (const target of ["darwin-arm64", "linux-arm64", "linux-x64"]) {
    const output = join(root, target);
    await unpackPayload({ assets: input, output, target });
    assert.deepEqual((await readdir(output)).sort(), ["manifest.json", "version.json", target].sort());
    for (const file of ["manifest.json", "version.json"]) assert.deepEqual(await readFile(join(output, file)), await readFile(join(input, file)));
    for (const [file] of targetFiles(target)) assert.deepEqual(await readFile(join(output, target, file)), await readFile(join(input, `${file}-${target}`)));
  }
});

test("supplied Mac payloads never call the backend builder and must survive packaging byte-for-byte", async t => {
  const root = await scratch(t);
  await assets(join(root, "assets"));
  const payload = join(root, "payload");
  await unpackPayload({ assets: join(root, "assets"), target: "darwin-arm64", output: payload });
  const out = join(root, "out");
  let packaged = 0;
  let substitute = false;
  const options = {
    apps: ["minicode"], identity: "release", backend: "/synthetic/backend", payload, out,
    run: runGit, codesign, signing: "synthetic signing identity",
    build: () => { throw new Error("The supplied-payload branch must not build the backend"); },
    execute: async (program, args) => {
      if (program !== "cargo") return;
      packaged++;
      const destination = join(bundlePath(out, { app: "minicode", identity: "release", bundleName: "Minicode" }), "Contents/Resources/host-payload");
      await mkdir(dirname(destination), { recursive: true });
      await cp(payload, destination, { recursive: true });
      await placeNotices(dirname(destination));
      if (substitute) {
        const manifest = JSON.parse(await readFile(join(destination, "manifest.json")));
        const bytes = "valid substituted host";
        await writeFile(join(destination, "darwin-arm64/minicode-host"), bytes);
        manifest.files['darwin-arm64/minicode-host'] = { sha256: sha(bytes), size: bytes.length, mode: 0o700 };
        const metadata = JSON.stringify(manifest);
        await writeFile(join(destination, "manifest.json"), metadata);
        const version = JSON.parse(await readFile(join(destination, "version.json")));
        version.buildId = sha(metadata);
        await writeFile(join(destination, "version.json"), JSON.stringify(version));
      }
      assert.equal(args[args.indexOf("--payload") + 1], payload);
    },
  };
  await packageMacos(options);
  assert.equal(packaged, 1);
  const destination = join(out, "minicode-release/bundle/macos/Minicode.app/Contents/Resources/host-payload");
  await assertPayloadMatches(payload, destination, { target: "darwin-arm64", platform: "darwin", run: codesign });
  substitute = true;
  await assert.rejects(packageMacos(options), /manifest.json: expected SHA-256 .* actual/);
  assert.equal(packaged, 2);
  const stamp = JSON.parse(await readFile(join(payload, "version.json")));
  stamp.stamp.commit = "b".repeat(40);
  await writeFile(join(payload, "version.json"), JSON.stringify(stamp));
  await assert.rejects(packageMacos(options), /not a{40}/);
  assert.equal(packaged, 2);
});

test("the supplied Linux branch mounts the artifact read-only and cannot reach a backend build", async t => {
  const root = await scratch(t);
  await assets(join(root, "assets"));
  const payload = join(root, "payload");
  await unpackPayload({ assets: join(root, "assets"), target: "linux-arm64", output: payload });
  const steps = await packageLinux({ arch: "arm64", identity: "release", backend: "/synthetic/backend", payload, out: join(root, "out"), dry: true, runGit });
  assert.ok(!steps.some(step => step.source));
  const pack = steps.find(step => step.args?.includes("/work/desktop/scripts/docker/package-linux.sh"));
  assert.ok(pack.args.includes(`${payload}:/input-payload:ro`));
  assert.equal(pack.args.at(-1), "/input-payload");
  await mkdir(join(root, "bin"));
  const log = join(root, "cargo.log");
  const cargo = join(root, "bin/cargo");
  await writeFile(cargo, `#!/bin/sh\necho "$*" >> '${log}'\ncase "$1" in nextest) exit 0 ;; run) exit 17 ;; *) echo 'Backend builder must not run' >&2; exit 99 ;; esac\n`);
  await chmod(cargo, 0o755);
  let script = await readFile(join(repository, "desktop/scripts/docker/package-linux.sh"), "utf8");
  script = script.replaceAll("/work", repository.replace(/\/$/, "")).replaceAll("/out", join(root, "out")).replace("pack=/tmp/pack", `pack='${join(root, "pack")}'`);
  const isolated = join(root, "package-linux.sh");
  await writeFile(isolated, script);
  const result = spawnSync("bash", [isolated, "linux-arm64", "release", REVISION, "Minicode", "minicode", "Minicode-linux-arm64", payload], { encoding: "utf8", timeout: 20_000, env: { ...process.env, PATH: `${join(root, "bin")}:${process.env.PATH}` } });
  assert.equal(result.status, 17, result.stdout + result.stderr);
  const calls = await readFile(log, "utf8");
  assert.match(calls, /run --locked -p minicode-package/);
  assert.doesNotMatch(calls, /xtask|zigbuild|--bin minicode-host/);
});

test("the source archive excludes maintainer notes and local build files", async t => {
  const root = await scratch(t);
  const git = (...args) => execFileSync("git", ["-C", root, ...args], { encoding: "utf8", timeout: 10_000 }).trim();
  git("init", "-q");
  await cp(join(repository, ".gitattributes"), join(root, ".gitattributes"));
  const omitted = ["TODO.md", "desktop/TODO.md", "docs/plans/fixture.md", "docs/specs/fixture.md", "docs/research/fixture.md", "backend/docs/plans/fixture.md", "backend/docs/research/fixture.md", "backend/docs/owner-checks/fixture.md", ".agents/skills/minicode-owner-db-migration/SKILL.md", ".env", "mobile/.env.local", "mobile/credentials.json", "mobile/minibot-mobile/google-services.json"];
  const retained = ["README.md", "desktop/TODO.fixture.md", "docs/features/fixture.md", "backend/docs/protocol.md", "mobile/.env.example"];
  for (const path of [...omitted, ...retained]) {
    const destination = join(root, path);
    await mkdir(dirname(destination), { recursive: true });
    await writeFile(destination, "synthetic fixture\n");
  }
  git("add", "-f", "--", ".gitattributes", ...omitted, ...retained);
  const archive = join(root, "export.tar");
  git("archive", "--format=tar", `--output=${archive}`, git("write-tree"));
  const entries = new Set(execFileSync("tar", ["-tf", archive], { encoding: "utf8", timeout: 10_000 }).trim().split("\n"));
  for (const path of omitted) assert.ok(!entries.has(path), `exported private path: ${path}`);
  for (const path of retained) assert.ok(entries.has(path), `missing public path: ${path}`);
});

test("release repository follows a synthetic GitHub origin before and after a rename", async t => {
  const root = await scratch(t);
  execFileSync("git", ["-C", root, "init", "-q"], { timeout: 10_000 });
  assert.throws(() => releaseRepository(root), /Cannot resolve/);
  execFileSync("git", ["-C", root, "remote", "add", "origin", "git@github.com:fixture/before.git"], { timeout: 10_000 });
  assert.equal(releaseRepository(root), "fixture/before");
  for (const url of ["https://github.com/fixture/after.git", "ssh://git@github.com/fixture/after.git"]) {
    execFileSync("git", ["-C", root, "remote", "set-url", "origin", url], { timeout: 10_000 });
    assert.equal(releaseRepository(root), "fixture/after");
  }
  assert.equal(releaseRepository(root, "ci/repository"), "ci/repository");
  assert.throws(() => releaseRepository(root, "../bad"), /Invalid release repository/);
  execFileSync("git", ["-C", root, "remote", "set-url", "origin", "/tmp/not-github"], { timeout: 10_000 });
  assert.throws(() => releaseRepository(root), /Unrecognized GitHub origin/);
});

test("local payload builds pass the renamed repository to the daemon's existing build input", async t => {
  const root = await scratch(t);
  execFileSync("git", ["-C", root, "init", "-q"], { timeout: 10_000 });
  execFileSync("git", ["-C", root, "remote", "add", "origin", "https://github.com/fixture/renamed.git"], { timeout: 10_000 });
  await assets(join(root, "assets"));
  const output = join(root, "payload");
  await unpackPayload({ assets: join(root, "assets"), target: "linux-x64", output });
  const bin = join(root, "bin");
  await mkdir(bin);
  const log = join(root, "builder.log");
  await writeFile(join(bin, "cargo"), `#!/bin/sh\nprintf '%s\\n' "$MINICODE_RELEASE_REPO $*" >> '${log}'\n`);
  await chmod(join(bin, "cargo"), 0o755);
  const path = process.env.PATH;
  try {
    process.env.PATH = `${bin}:${path}`;
    assert.equal(await buildPayload({ backend: root, target: "linux-x64", output, targetDir: join(root, "target") }), 0);
  } finally { process.env.PATH = path; }
  const calls = (await readFile(log, "utf8")).trim().split("\n");
  assert.equal(calls.length, 2);
  assert.ok(calls.every(line => line.startsWith("fixture/renamed xtask payload ")));
  assert.ok(calls.some(line => line.includes("--check")));
});
