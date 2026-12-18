import { spawnSync } from "node:child_process";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const native = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const ERROR_LINES = 6;

function cargo(args) {
  const result = spawnSync("cargo", args, { cwd: native, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (result.error) throw new Error(`cannot run cargo: ${result.error.message}`);
  return { code: result.status ?? 1, stdout: result.stdout, stderr: result.stderr };
}

export function members(metadata) {
  const ids = new Set(metadata.workspace_members);
  return metadata.packages.filter((pkg) => ids.has(pkg.id)).map((pkg) => pkg.name).sort();
}

export function checkAlone(names, run = cargo) {
  return names.map((name) => {
    const { code, stderr } = run(["check", "--locked", "--quiet", "-p", name]);
    const errors = stderr.split("\n").filter((line) => /^error|^\s+-->/.test(line)).slice(0, ERROR_LINES);
    return { name, ok: code === 0, errors: code === 0 ? [] : errors.length ? errors : [`cargo exited ${code}`] };
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const metadata = cargo(["metadata", "--locked", "--no-deps", "--format-version", "1"]);
  if (metadata.code !== 0) {
    console.error(metadata.stderr);
    process.exit(1);
  }
  const results = checkAlone(members(JSON.parse(metadata.stdout)));
  for (const { name, ok, errors } of results) {
    console.log(`alone: ${name} ${ok ? "ok" : "FAILS"}`);
    for (const line of errors) console.log(`  ${line}`);
  }
  const failed = results.filter((result) => !result.ok).map((result) => result.name);
  if (failed.length) {
    console.error(`alone: ${failed.length} of ${results.length} crates do not build on their own (${failed.join(", ")}); declare the features each uses in its own dependencies`);
    process.exit(1);
  }
  console.log(`alone: all ${results.length} crates build on their own`);
}
