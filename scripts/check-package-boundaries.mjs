import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { builtinModules, createRequire } from "node:module";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(join(repository, "package.json"));
const ts = require("typescript");
const normalize = path => path.replaceAll("\\", "/");
const builtins = new Set(builtinModules.map(name => name.replace(/^node:/, "")));
const edges = {
  protocol: [], theme: [], host: ["protocol"], core: ["host", "protocol", "theme"], client: ["core", "host", "protocol"],
  minibot: ["client", "core", "protocol"], modals: [],
  "platform-native": ["client", "core", "host", "protocol"],
  "ui-native": ["core", "protocol", "modals", "theme"],
};
function files(directory) {
  if (!existsSync(directory)) return [];
  return readdirSync(directory).flatMap(name => {
    const path = join(directory, name);
    return statSync(path).isDirectory() ? files(path) : /\.[cm]?[jt]sx?$/.test(name) && !/\.(test|testHelpers)\./.test(name) && !normalize(path).includes("/testing/") ? [path] : [];
  });
}
function flavor(owner, file) {
  const path = normalize(relative(owner.path, file));
  if (owner.kind !== "packages") return "app";
  if (owner.id === "ui-native" || owner.id === "platform-native") return owner.id;
  if (owner.id === "modals") return path === "src/gorhom.tsx" ? "ui-native" : "react";
  if (["src/react.tsx", "src/demoReact.tsx"].includes(path)) return "react";
  return "headless";
}
function externalAllowed(kind, spec) {
  if (kind === "app") return true;
  if (builtins.has(spec.replace(/^node:/, "")) || spec.startsWith("node:")) return false;
  if (spec.startsWith("@tauri-apps/")) return false;
  if (spec === "react" || spec.startsWith("react/")) return kind !== "headless";
  if (spec === "react-dom" || spec.startsWith("react-dom/")) return false;
  if (/^(react-native|expo|@expo\/|@gorhom\/|@react-native)/.test(spec)) {
    if (!["platform-native", "ui-native"].includes(kind)) return false;
    return kind !== "ui-native" || !/(secure-store|file-system|network|crypto|camera|image-picker|document-picker)/.test(spec);
  }
  return true;
}
export function checkPackageBoundaries(root = repository) {
  const owners = [];
  const violations = [];
  for (const path of [...Object.keys(edges).map(id => `packages/${id}`), ...["minicode-mobile", "minibot-mobile"].map(id => `mobile/${id}`)]) {
    if (!existsSync(join(root, path, "package.json"))) violations.push(`missing expected package ${path}`);
  }
  for (const kind of ["packages", "mobile"]) {
    if (!existsSync(join(root, kind))) { violations.push(`missing root ${kind}`); continue; }
    for (const id of readdirSync(join(root, kind))) {
      const path = join(root, kind, id), manifestPath = join(path, "package.json");
      if (!existsSync(manifestPath)) continue;
      const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
      const configPath = ts.findConfigFile(path, ts.sys.fileExists);
      const config = configPath && ts.readConfigFile(configPath, ts.sys.readFile);
      const options = config ? ts.parseJsonConfigFileContent(config.config, ts.sys, dirname(configPath)).options : {};
      owners.push({ id, kind, path, manifest, options: { ...options, moduleResolution: ts.ModuleResolutionKind.Bundler, module: ts.ModuleKind.ESNext } });
    }
  }
  const showcase = `${normalize(join(root, "packages/host/src/mock/showcase"))}/`;
  const byName = new Map(owners.map(owner => [owner.manifest.name, owner]));
  const ownerOf = file => owners.find(owner => file.startsWith(`${owner.path}/`));
  const resolveFile = path => [path, `${path}.ts`, `${path}.tsx`, join(path, "index.ts"), join(path, "index.tsx")].find(path => existsSync(path) && statSync(path).isFile());
  const report = (file, spec, reason) => violations.push(`${normalize(relative(root, file))}: ${spec}: ${reason}`);
  const edge = (owner, target) => owner.kind !== "packages" ? target.kind === "packages" || target === owner
    : target.kind === "packages" && (target === owner || edges[owner.id]?.includes(target.id));
  for (const owner of owners) {
    for (const field of ["dependencies", "peerDependencies", "optionalDependencies"]) for (const name of Object.keys(owner.manifest[field] ?? {})) {
      const target = byName.get(name);
      if (target && !edge(owner, target)) report(join(owner.path, "package.json"), name, "forbidden package dependency");
    }
    const sources = files(join(owner.path, "src"));
    if (!sources.length) report(owner.path, "src", "no eligible production source");
    for (const file of sources) {
      const source = ts.createSourceFile(file, readFileSync(file, "utf8"), ts.ScriptTarget.Latest, true);
      const imports = [];
      const typeOnly = new Set();
      const visit = node => {
        if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) && node.moduleSpecifier && ts.isStringLiteralLike(node.moduleSpecifier)) {
          imports.push(node.moduleSpecifier.text);
          if (ts.isImportDeclaration(node) && node.importClause?.isTypeOnly) typeOnly.add(node.moduleSpecifier.text);
        }
        if (ts.isCallExpression(node) && (node.expression.kind === ts.SyntaxKind.ImportKeyword || ts.isIdentifier(node.expression) && node.expression.text === "require")) {
          if (node.arguments[0] && ts.isStringLiteralLike(node.arguments[0])) imports.push(node.arguments[0].text);
          else report(file, node.getText(source), "unresolved dynamic import");
        }
        ts.forEachChild(node, visit);
      };
      visit(source);
      for (const spec of imports) {
        const kind = flavor(owner, file);
        if (!externalAllowed(kind, spec)) { report(file, spec, `forbidden ${kind} import`); continue; }
        let targetFile;
        const workspace = [...byName.keys()].find(name => spec === name || spec.startsWith(`${name}/`));
        if (workspace) {
          const target = byName.get(workspace);
          const entry = spec === workspace ? "." : `.${spec.slice(workspace.length)}`;
          const exported = target.manifest.exports?.[entry];
          if (typeof exported === "string") targetFile = resolveFile(resolve(target.path, exported));
          if (!targetFile) { report(file, spec, "unresolved workspace entry"); continue; }
        } else targetFile = ts.resolveModuleName(spec, file, owner.options, ts.sys).resolvedModule?.resolvedFileName;
        if (!targetFile && spec.startsWith(".")) targetFile = resolveFile(resolve(dirname(file), spec));
        if (!targetFile) continue;
        const target = ownerOf(targetFile);
        if (!target) continue;
        if (normalize(targetFile).startsWith(showcase) && !normalize(file).startsWith(showcase) && !typeOnly.has(spec)) { report(file, spec, "recording demo content in an app; only desktop/mock-server loads it"); continue; }
        if (!edge(owner, target)) { report(file, spec, "forbidden resolved package edge"); continue; }
        const targetKind = flavor(target, targetFile);
        if (kind === "headless" && targetKind !== "headless" || owner.id === "modals" && kind === "react" && targetKind === "ui-native")
          report(file, spec, "platform entry imported through a headless entry");
        if (owner.kind === "packages" && target === owner && !spec.startsWith(".") && spec.startsWith(owner.manifest.name)) report(file, spec, "package self-import");
      }
    }
  }
  return violations.sort();
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const violations = checkPackageBoundaries(resolve(process.argv[2] ?? repository));
  if (violations.length) { console.error(violations.join("\n")); process.exitCode = 1; }
  else console.log("package boundaries: ok");
}
