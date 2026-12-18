import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, posix, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const REQUIRED_ROOTS = ["backend", "desktop", "mobile", "packages"];
export const RETIRED_ROOTS = ["apps", "native", ...["ui-dom", "platform-desktop"].map(name => `packages/${name}`)];
const retired = /(?:apps\/(?:minicode|minibot)-pc|packages\/(?:ui-dom|platform-desktop)|@minicode\/(?:minicode-pc|minibot-pc|ui-dom|platform-desktop)|(?<![\w./@-])native\/(?:scripts|apps|crates|parity|packaging|mock-server|vendor|editor-format|replay)\/)\b/g;
const climbing = /(?<![\w./-])((?:\.\.\/)+)(apps|native|packages\/(?:ui-dom|platform-desktop))(?![\w-])/g;
const joinedRetiredRoot = /\b(?:join|resolve)\(\s*(?:repository|root),\s*["']apps["']/;
const ignored = new Set([".git", "node_modules", "target", "dist", ".expo", ".wire-target", ".replay-target", ".payload-target", "vendor"]);
const historical = new Map([
  ["desktop/parity/states.json", "deferred React capture fixture provenance"],
  ["desktop/scripts/input-origins.json", "commit-qualified native input provenance"],
  ["packages/core/vectors/manifest.json", "commit-qualified frozen vector provenance"],
  ["mobile/minibot-mobile/src/live/BackgroundTasks.tsx", "React style provenance comment"],
  ["mobile/minibot-mobile/src/live/Conversation.tsx", "React style provenance comment"],
  ["mobile/minibot-mobile/src/live/Requests.tsx", "React style provenance comment"],
  ["mobile/minibot-mobile/src/live/TurnErrors.tsx", "React style provenance comment"],
  ["packages/core/scripts/vectors/turnItems.ts", "characterized React data shape comment"],
  ["packages/minibot/src/mockWorld.ts", "frozen Markdown table sample in mock world"],
  ["backend/crates/core/sessions/src/core/usage_resume.rs", "historical client rule provenance comment"],
  ["backend/server/tests/it/sessions/usage_resume.rs", "historical client rule provenance comment"],
]);

function files(root, directory = "") {
  return readdirSync(join(root, directory), { withFileTypes: true }).flatMap(entry => {
    if (ignored.has(entry.name)) return [];
    const path = directory ? `${directory}/${entry.name}` : entry.name;
    return entry.isDirectory() ? files(root, path) : entry.isFile() ? [path] : [];
  });
}

export function checkMonorepoLayout(root = repository) {
  const errors = [];
  for (const path of REQUIRED_ROOTS) if (!existsSync(join(root, path))) errors.push(`missing required root ${path}`);
  for (const path of RETIRED_ROOTS) if (existsSync(join(root, path))) errors.push(`retired directory ${path} must not exist`);
  let scanned = 0;
  const classified = [];
  for (const path of files(root)) {
    const buffer = readFileSync(join(root, path));
    if (buffer.includes(0)) continue;
    scanned++;
    const history = /^(?:backend\/)?docs\/(?:plans|research)\//.test(path) || path.startsWith("desktop/parity/corpus/");
    buffer.toString("utf8").split("\n").forEach((line, index) => {
      if (joinedRetiredRoot.test(line)) errors.push(`${path}:${index + 1}: operational join into retired apps root: ${line.trim()}`);
      for (const [, climbs, name] of history ? [] : line.matchAll(climbing)) {
        const target = posix.normalize(posix.join(posix.dirname(path), climbs + name));
        if (RETIRED_ROOTS.includes(target)) errors.push(`${path}:${index + 1}: relative reference to retired root ${target}: ${line.trim()}`);
      }
      const matches = [...line.matchAll(retired)];
      if (!matches.length) return;
      const where = `${path}:${index + 1}`;
      if (history) {
        classified.push(`${where}: historical plan/research or frozen corpus`);
        return;
      }
      const reason = historical.get(path);
      const jsonProvenance = path === "desktop/parity/states.json" ? line.includes('"deferred"')
        : path === "packages/core/vectors/manifest.json" ? /"origin":\{"commit":"[a-f0-9]{40}"/.test(line)
        : path === "desktop/scripts/input-origins.json" && /"commit":\s*"[a-f0-9]{40}"/.test(buffer.toString("utf8"));
      const markdownSample = path === "packages/minibot/src/mockWorld.ts" && /^\s*"\| `pnpm /.test(line);
      if (reason && (jsonProvenance || markdownSample || /^\s*(?:\/\/|\/\*\*)/.test(line))) {
        classified.push(`${where}: ${reason}`);
        return;
      }
      const baselineSource = path === "desktop/parity/baseline-sources.txt"
        && /^[a-f0-9]{40}:(?:[\w.-]+\/)+[\w.-]+$/.test(line);
      const provenanceText = baselineSource || /\.(?:md|toml)$/.test(path) || /^source = "/.test(line);
      const operational = matches.filter(match => !provenanceText || !/[a-f0-9]{40}:$/.test(line.slice(0, match.index)));
      if (operational.length) errors.push(`${where}: operational reference to retired tree: ${line.trim()}`);
      else classified.push(`${where}: immutable Git-qualified provenance`);
    });
  }
  return { errors, scanned, classified };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const result = checkMonorepoLayout(resolve(process.argv[2] ?? repository));
  if (result.errors.length) {
    console.error(result.errors.join("\n"));
    process.exitCode = 1;
  } else {
    console.log(`monorepo layout: ok (required roots: ${REQUIRED_ROOTS.join(", ")}; ${result.scanned} text files scanned; ${result.classified.length} historical/provenance references)`);
  }
}
