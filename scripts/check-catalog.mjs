import { execFileSync } from "node:child_process";
import { readFileSync, realpathSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = realpathSync(resolve(process.argv[2] ?? join(dirname(fileURLToPath(import.meta.url)), "..")));
const pnpmJson = args => {
  const output = execFileSync("pnpm", args, { cwd: root, encoding: "utf8", timeout: 30_000 });
  return output.trim() ? JSON.parse(output) : undefined;
};
const catalogs = pnpmJson(["config", "get", "catalogs", "--json"]) ?? {};
catalogs.default = pnpmJson(["config", "get", "catalog", "--json"]) ?? catalogs.default ?? {};
const packages = pnpmJson(["ls", "-r", "--depth", "-1", "--json"]);
const used = new Set();
const violations = [];

for (const { path } of packages) {
  const manifestPath = join(path, "package.json");
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  for (const field of ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"]) {
    for (const [name, spec] of Object.entries(manifest[field] ?? {})) {
      if (spec.startsWith("workspace:")) continue;
      if (!spec.startsWith("catalog:")) {
        violations.push(`${relative(root, manifestPath).replaceAll("\\", "/")}: ${name} uses "${spec}", expected a catalog: reference`);
      } else {
        used.add(`${spec.slice("catalog:".length) || "default"}:${name}`);
      }
    }
  }
}

let entries = 0;
for (const [catalog, dependencies] of Object.entries(catalogs)) {
  for (const name of Object.keys(dependencies)) {
    entries += 1;
    if (!used.has(`${catalog}:${name}`)) {
      violations.push(`pnpm-workspace.yaml: catalog ${catalog} entry ${name} is used by no package`);
    }
  }
}

if (violations.length) {
  console.error(violations.join("\n"));
  process.exitCode = 1;
} else {
  console.log(`catalog: ok (${packages.length} packages, ${entries} entries)`);
}
