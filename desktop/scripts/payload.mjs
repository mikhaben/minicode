import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { chmod, copyFile, mkdir, mkdtemp, readFile, readdir, rename, rm, stat } from "node:fs/promises";
import { dirname, isAbsolute, join } from "node:path";
import { helperRequirement } from "./app-identity.mjs";

export function payloadTarget({ target = process.env.MINICODE_PAYLOAD_TARGET, platform = process.platform, arch = process.arch } = {}) {
  const supported = ["darwin-arm64", "linux-x64", "linux-arm64"];
  if (target !== undefined) {
    if (supported.includes(target)) return target;
    throw new Error(`Unsupported payload target ${target}; expected ${supported.join(", ")}`);
  }
  const native = `${platform}-${arch}`;
  if (supported.includes(native)) return native;
  throw new Error(`Unsupported payload platform ${platform}, arch ${arch}`);
}

export function targetFiles(target) {
  return target.startsWith("darwin-")
    ? [["minicode-host", 0o700], ["Info.plist", 0o600], ["CodeResources", 0o600]]
    : [["minicode-host", 0o700]];
}

export function releaseRepository(root, explicit = process.env.MINICODE_RELEASE_REPO, { optional = false } = {}) {
  let repo = explicit;
  if (repo === undefined) {
    const result = spawnSync("git", ["-C", root, "remote", "get-url", "origin"], { encoding: "utf8", timeout: 10_000 });
    if (result.status !== 0 && optional) return undefined;
    if (result.status !== 0) throw new Error(`Cannot resolve GitHub release repository from ${root}'s origin; set MINICODE_RELEASE_REPO to owner/name`);
    const origin = result.stdout.trim();
    const match = /^(?:https:\/\/github\.com\/|git@github\.com:|ssh:\/\/git@github\.com\/)([^/]+\/[^/]+?)\/?$/.exec(origin);
    if (!match && optional) return undefined;
    if (!match) throw new Error(`Unrecognized GitHub origin for ${root}; expected github.com over HTTPS or SSH, or set MINICODE_RELEASE_REPO to owner/name`);
    repo = match[1].replace(/\.git$/, "");
  }
  if (!/^[A-Za-z0-9][\w.-]*\/[A-Za-z0-9][\w.-]*$/.test(repo)) throw new Error("Invalid release repository; expected owner/name");
  return repo;
}

export async function sha256(path) {
  const hash = createHash("sha256");
  for await (const bytes of createReadStream(path)) hash.update(bytes);
  return hash.digest("hex");
}

export function downloadAssets(repo, tag, assets, directory, gh = process.env.MINICODE_GH_BINARY || "gh") {
  if (!/^[\w.-]+\/[\w.-]+$/.test(repo)) throw new Error(`Invalid release repository: ${repo}`);
  if (!/^v[^\s/]+$/.test(tag)) throw new Error(`Invalid release tag: ${tag}`);
  const args = ["release", "download", tag, "--repo", repo,
    ...assets.flatMap(asset => ["--pattern", asset]), "--dir", directory];
  return new Promise((resolveExit, reject) => {
    const child = spawn(gh, args, { stdio: "inherit" });
    child.once("error", reject);
    child.once("close", (code, signal) => {
      if (code === 0) resolveExit();
      else reject(new Error(`gh release download ${tag} ended with ${signal ?? `exit ${code}`}`));
    });
  });
}

export async function verifyHash(path, expected) {
  if (!/^[a-f0-9]{64}$/.test(expected)) throw new Error(`Invalid SHA-256 for ${path}: ${expected}`);
  const actual = await sha256(path);
  if (actual !== expected) throw new Error(`${path}: expected SHA-256 ${expected}, actual ${actual}`);
}

export async function unpackPayload({ output, assets, target = payloadTarget() }) {
  if (typeof output !== "string" || !isAbsolute(output)) throw new Error("unpackPayload requires an absolute output directory");
  target = payloadTarget({ target });
  const files = targetFiles(target);
  const parent = dirname(output);
  await mkdir(parent, { recursive: true });
  const staging = await mkdtemp(join(parent, ".host-payload-"));
  const backup = join(staging, "previous");
  let preserveBackup = false;
  try {
    for (const asset of ["manifest.json", "version.json", ...files.map(([file]) => `${file}-${target}`)]) {
      await copyFile(join(assets, asset), join(staging, asset));
    }
    const manifestPath = join(staging, "manifest.json");
    const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
    const version = JSON.parse(await readFile(join(staging, "version.json"), "utf8"));
    if (manifest.version !== 1) throw new Error(`manifest.json: expected format version 1, actual ${manifest.version}`);
    await verifyHash(manifestPath, version.buildId);
    await mkdir(join(staging, target));
    for (const [file, mode] of files) {
      const entry = manifest.files?.[`${target}/${file}`];
      if (!entry || entry.mode !== mode || !Number.isSafeInteger(entry.size) || entry.size < 0) {
        throw new Error(`manifest.json: missing or invalid ${target}/${file} entry (expected mode 0${mode.toString(8)} and a nonnegative size)`);
      }
      const asset = `${file}-${target}`;
      const downloaded = join(staging, asset);
      const size = (await stat(downloaded)).size;
      if (size !== entry.size) throw new Error(`${asset}: expected size ${entry.size}, actual ${size}`);
      await verifyHash(downloaded, entry.sha256);
      await chmod(downloaded, file === "minicode-host" && target.startsWith("linux-") ? 0o755 : entry.mode);
      await rename(downloaded, join(staging, target, file));
    }
    const payload = join(staging, "payload");
    await mkdir(payload);
    for (const name of ["manifest.json", "version.json", target]) {
      await rename(join(staging, name), join(payload, name));
    }
    let previous = false;
    try { await rename(output, backup); previous = true; }
    catch (error) { if (error.code !== "ENOENT") throw error; }
    try { await rename(payload, output); }
    catch (error) {
      if (previous) {
        try { await rename(backup, output); }
        catch (rollback) {
          preserveBackup = true;
          throw new Error(`Payload replacement failed: ${error.message}; restore failed: ${rollback.message}. Previous payload preserved at ${backup}`);
        }
      }
      throw error;
    }
    console.log(`Unpacked ${version.version} ${target} payload from ${assets} at ${output}`);
  } finally {
    if (!preserveBackup) await rm(staging, { recursive: true, force: true });
  }
}


export async function validatePackagedPayload(dir, { target: selected, platform = process.platform, run } = {}) {
  if (selected !== undefined) payloadTarget({ target: selected });
  const manifestPath = join(dir, "manifest.json");
  const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
  const { buildId } = JSON.parse(await readFile(join(dir, "version.json"), "utf8"));
  if (manifest.version !== 1) throw new Error(`${manifestPath}: expected format version 1, actual ${manifest.version}`);
  await verifyHash(manifestPath, buildId);
  const entries = Object.entries(manifest.files ?? {});
  if (entries.length === 0) throw new Error(`${manifestPath} lists no files`);
  const present = new Set((await readdir(dir)).filter(name => !["manifest.json", "version.json"].includes(name)));
  const required = new Set(selected ? [selected, ...present] : entries.map(([name]) => name.split("/")[0]));
  for (const target of required) {
    for (const [file] of targetFiles(payloadTarget({ target }))) {
      if (!manifest.files[`${target}/${file}`]) throw new Error(`${manifestPath}: missing required ${target}/${file} entry`);
    }
  }
  const targets = new Set();
  for (const [name, entry] of entries) {
    const [target, file] = name.split("/");
    const policy = new Map(targetFiles(payloadTarget({ target }))).get(file);
    if (name !== `${target}/${file}` || policy === undefined || entry.mode !== policy) {
      throw new Error(`${manifestPath}: ${name} records mode ${entry.mode?.toString(8)}, outside the payload's policy`);
    }
    if (!required.has(target)) continue;
    const path = join(dir, name);
    const { size, mode } = await stat(path);
    if (size !== entry.size) throw new Error(`${path}: expected size ${entry.size}, actual ${size}`);
    await verifyHash(path, entry.sha256);
    const expected = platform === "linux" && file === "minicode-host" ? 0o755 : entry.mode;
    if ((mode & 0o777) !== expected) {
      throw new Error(`${path}: expected mode 0${expected.toString(8)}, actual 0${(mode & 0o777).toString(8)}`);
    }
    targets.add(target);
  }
  if (platform === "darwin") {
    for (const target of targets) {
      if (target.startsWith("darwin-")) await helperRequirement(join(dir, target), run);
    }
  }
  return buildId;
}

export async function assertPayloadMatches(input, packaged, options) {
  await validatePackagedPayload(input, options);
  await validatePackagedPayload(packaged, options);
  for (const file of ["manifest.json", "version.json"]) {
    await verifyHash(join(packaged, file), await sha256(join(input, file)));
  }
}
