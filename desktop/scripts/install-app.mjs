import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { nativeApp } from "./package-macos.mjs";
import { installApp } from "./install.mjs";

try {
  const { values } = parseArgs({ options: { app: { type: "string", multiple: true }, release: { type: "string" }, "dry-run": { type: "boolean", default: false } } });
  if (!values.app) throw new Error("--app minicode|minibot is required");
  const apps = await Promise.all([...new Set(values.app)].map(app => nativeApp(app, "release")));
  const args = [...(values.release ? ["--release", values.release] : []), ...(values["dry-run"] ? ["--dry-run"] : [])];
  for (const [index, app] of apps.entries()) {
    await installApp(resolve(dirname(fileURLToPath(import.meta.url)), ".."), app, args, { apps: apps.map(app => app.app), built: index > 0 });
  }
} catch (error) {
  console.error(`install-app: ${error.message}`);
  process.exitCode = 1;
}
