import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { chmod } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { releaseRepository } from "./payload.mjs";

function cargoPayload(args, { backend, output, targetDir, releaseRepo }) {
  return new Promise(resolveExit => {
    const env = { ...process.env, CARGO_TARGET_DIR: targetDir };
    if (releaseRepo) env.MINICODE_RELEASE_REPO = releaseRepo;
    else delete env.MINICODE_RELEASE_REPO;
    const child = spawn("cargo", ["xtask", "payload", ...args, "--out", output], {
      cwd: backend,
      env,
      stdio: "inherit",
    });
    child.on("error", error => {
      console.error(`build-payload: ${error.message}`);
      resolveExit(1);
    });
    child.on("exit", (code, signal) => {
      if (signal) console.error(`build-payload: cargo ended with ${signal}`);
      resolveExit(code ?? 1);
    });
  });
}

export const BACKEND = fileURLToPath(new URL("../../backend", import.meta.url));

export async function buildPayload({ backend, target, output, targetDir, allAvailable = false, run = cargoPayload }) {
  for (const [name, value] of Object.entries({ backend, target, output, targetDir })) if (typeof value !== "string" || !value) throw new Error(`buildPayload requires explicit ${name}`);
  const options = { backend, output, targetDir, releaseRepo: releaseRepository(backend, undefined, { optional: true }) };
  const selection = ["--target", target, ...(allAvailable ? ["--all-available"] : [])];
  let code = await run(selection, options);
  if (code === 0) code = await run(["--check", ...selection], options);
  if (code === 0) {
    if (target.startsWith("linux-")) await chmod(join(output, target, "minicode-host"), 0o755);
    const manifest = JSON.parse(readFileSync(join(output, "manifest.json"), "utf8"));
    const targets = [...new Set(Object.keys(manifest.files).map(path => path.split("/")[0]))];
    console.log(`Payload targets: ${targets.join(", ")}`);
  }
  return code;
}
