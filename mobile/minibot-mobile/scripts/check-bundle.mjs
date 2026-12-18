import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const LIMIT = 4_036_289 + 150_000;
const root = fileURLToPath(new URL("..", import.meta.url));
const out = mkdtempSync(join(tmpdir(), "minibot-bundle-"));
try {
  try {
    execFileSync("npx", ["expo", "export", "--platform", "ios", "--no-bytecode", "--output-dir", out], {
      cwd: root, stdio: "pipe", env: { ...process.env, EXPO_OFFLINE: "1", EXPO_NO_TELEMETRY: "1" },
    });
  } catch (error) {
    console.error(`bundle: expo export failed\n${error.stdout ?? ""}${error.stderr ?? ""}`);
    throw error;
  }
  const bundle = JSON.parse(readFileSync(join(out, "metadata.json"), "utf8")).fileMetadata.ios.bundle;
  const size = statSync(join(out, bundle)).size;
  if (size > LIMIT) {
    console.error(`bundle: the MiniBot iOS bundle grew past its limit, ios_bundle_bytes=${LIMIT}, asked for ${size}. Find what entered the release graph (\`expo export --source-maps\`) before raising it.`);
    process.exitCode = 1;
  } else console.log(`bundle: ok (${size} of ${LIMIT} bytes)`);
} finally {
  rmSync(out, { recursive: true, force: true });
}
