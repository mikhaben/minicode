import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import ts from "typescript";
import { runGroup } from "./process-group.mjs";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const normalize = value => value.replaceAll("\\", "/");
const unwrap = node => {
  while (node && (ts.isAsExpression(node) || ts.isSatisfiesExpression(node) || ts.isParenthesizedExpression(node))) node = node.expression;
  return node;
};

export function inventory(root) {
  const schema = JSON.parse(readFileSync(join(root, "backend/server/schema/protocol.schema.json"), "utf8"));
  return Object.fromEntries(["methods", "topics", "clientRequests"].map(kind => {
    if (!schema[kind] || !Object.keys(schema[kind]).length) throw new Error(`empty ${kind} inventory`);
    return [kind, Object.entries(schema[kind]).filter(([, value]) => kind === "clientRequests" || value.attrs.webview).map(([name]) => name)];
  }));
}

function sourceFiles(directory) {
  return readdirSync(directory).flatMap(name => {
    const path = join(directory, name);
    if (statSync(path).isDirectory()) return ["__tests__", "testing", "mock", "demo"].includes(name) ? [] : sourceFiles(path);
    return /\.(ts|tsx)$/.test(name) && !/\.(test|testHelpers|d)\./.test(name) ? [path] : [];
  });
}

export function coreCallers(root) {
  const files = ["core", "client"].flatMap(name => sourceFiles(join(root, "packages", name, "src")));
  const program = ts.createProgram(files, {
    target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler, skipLibCheck: true, noEmit: true,
  });
  const checker = program.getTypeChecker();
  const callers = new Map(), references = new Map(), sinks = [];
  const kinds = { call: "methods", subscribe: "topics", onClientRequest: "clientRequests" };
  for (const file of files) {
    const source = program.getSourceFile(file);
    if (source.parseDiagnostics.length) throw new Error(`${file}: TypeScript parse error`);
    const visit = node => {
      if (ts.isIdentifier(node) && !ts.isImportSpecifier(node.parent) && !ts.isExportSpecifier(node.parent) &&
          !ts.isImportClause(node.parent) && !((ts.isFunctionDeclaration(node.parent) || ts.isVariableDeclaration(node.parent) ||
          ts.isParameter(node.parent) || ts.isPropertyAssignment(node.parent) || ts.isMethodDeclaration(node.parent)) && node.parent.name === node)) {
        let symbol = ts.isShorthandPropertyAssignment(node.parent) ? checker.getShorthandAssignmentValueSymbol(node.parent) : checker.getSymbolAtLocation(node);
        if (symbol?.flags & ts.SymbolFlags.Alias) symbol = checker.getAliasedSymbol(symbol);
        const declaration = symbol?.valueDeclaration;
        if (declaration) {
          const uses = references.get(declaration) ?? [];
          uses.push(node); references.set(declaration, uses);
        }
      }
      if (ts.isCallExpression(node)) {
        const target = checker.getResolvedSignature(node)?.declaration;
        if (target) {
          const group = callers.get(target) ?? [];
          group.push(node); callers.set(target, group);
          if (ts.isMethodSignature(target) && target.parent.name?.text === "HostDataSource" &&
              normalize(target.getSourceFile().fileName).endsWith("/packages/host/src/types.ts") && kinds[target.name.text]) {
            sinks.push({ call: node, kind: kinds[target.name.text] });
          }
          if (ts.isFunctionTypeNode(target) && ts.isTypeAliasDeclaration(target.parent) && target.parent.name.text === "MachineSubscribe" &&
              normalize(target.getSourceFile().fileName).endsWith("/packages/core/src/environments.ts")) {
            sinks.push({ call: node, kind: "topics" });
          }
          if (ts.isMethodSignature(target) && target.name.text === "subscribe" && target.parent.name?.text === "MachineAccess" &&
              normalize(target.getSourceFile().fileName).endsWith("/packages/client/src/types.ts")) {
            sinks.push({ call: node, kind: "topics" });
          }
          if (ts.isMethodSignature(target) && target.name.text === "execute" && target.parent.name?.text === "CommandRunner" &&
              normalize(target.getSourceFile().fileName).endsWith("/packages/client/src/commands.ts")) {
            sinks.push({ call: node, kind: "methods", argument: 2 });
          }
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(source);
  }
  function liveCaller(node, seen = new Set()) {
    for (let parent = node.parent; parent; parent = parent.parent) {
      const declaration = ts.isFunctionDeclaration(parent) ? parent :
        (ts.isArrowFunction(parent) || ts.isFunctionExpression(parent)) && ts.isVariableDeclaration(parent.parent) ? parent.parent : undefined;
      if (!declaration?.name) continue;
      if (seen.has(declaration)) return false;
      const next = new Set(seen); next.add(declaration);
      return (references.get(declaration) ?? []).some(reference => liveCaller(reference, next));
    }
    return true;
  }
  function literals(expression, seen = new Set()) {
    expression = unwrap(expression);
    if (!expression || seen.has(expression)) return [];
    const next = new Set(seen); next.add(expression);
    if (ts.isStringLiteralLike(expression)) return [expression.text];
    if (ts.isConditionalExpression(expression)) return [...literals(expression.whenTrue, next), ...literals(expression.whenFalse, next)];
    if (ts.isCallExpression(expression)) {
      const type = checker.getTypeAtLocation(expression);
      const parts = type.isUnion() ? type.types : [type];
      if (parts.every(part => part.isStringLiteral())) return parts.map(part => part.value);
    }
    if (ts.isIdentifier(expression)) {
      let symbol = checker.getSymbolAtLocation(expression);
      if (symbol?.flags & ts.SymbolFlags.Alias) symbol = checker.getAliasedSymbol(symbol);
      const entry = symbol?.valueDeclaration;
      if (entry && ts.isVariableDeclaration(entry)) return literals(entry.initializer, next);
      if (entry && ts.isParameter(entry)) {
        const fn = entry.parent, index = fn.parameters.indexOf(entry);
        return (callers.get(fn) ?? []).filter(call => liveCaller(call)).flatMap(call => literals(call.arguments[index], next));
      }
    }
    return [];
  }
  const used = { methods: [], topics: [], clientRequests: [] };
  for (const { call, kind, argument = 0 } of sinks) {
    if (!liveCaller(call)) continue;
    for (const name of literals(call.arguments[argument])) {
      const source = call.getSourceFile();
      const line = source.getLineAndCharacterOfPosition(call.getStart()).line + 1;
      used[kind].push({ name, source: `${normalize(relative(root, source.fileName))}:${line}`, function: "TypeScript core" });
    }
  }
  return used;
}

export function validate(capabilities, callers, allowlist) {
  const failures = [];
  for (const [kind, names] of Object.entries(capabilities)) {
    const used = new Set(callers[kind].map(entry => entry.name));
    for (const [name, reason] of Object.entries(allowlist[kind] ?? {})) {
      if (!names.includes(name)) failures.push(`${kind}: ${name}: unknown or non-webview allowlist entry`);
      else if (typeof reason !== "string" || !reason.trim()) failures.push(`${kind}: ${name}: allowlist reason is empty`);
      else if (used.has(name)) failures.push(`${kind}: ${name}: stale allowlist entry (has a production caller)`);
    }
    for (const name of names) {
      if (!used.has(name) && !Object.hasOwn(allowlist[kind] ?? {}, name)) failures.push(`${kind}: ${name}: no production caller or allowlisted reason`);
    }
  }
  for (const kind of Object.keys(allowlist)) if (!Object.hasOwn(capabilities, kind)) failures.push(`${kind}: unknown allowlist category`);
  return failures.sort();
}

export async function check({ root = repository, out, scanner } = {}) {
  const capabilities = inventory(root);
  const temp = mkdtempSync(join(tmpdir(), "minicode-capabilities-"));
  try {
    const nativeOut = join(temp, "native.json");
    const args = ["--root", root, "--out", nativeOut];
    const result = await runGroup(scanner ?? "cargo", scanner ? args : ["run", "--locked", "--quiet", "-p", "minicode-capabilities", "--", ...args], {
      cwd: join(repository, "desktop"), timeoutMs: 180_000,
    });
    if (result.code !== 0) throw new Error(result.stderr || `native scanner exited ${result.code}`);
    const native = JSON.parse(readFileSync(nativeOut, "utf8"));
    const core = coreCallers(root);
    const callers = Object.fromEntries(Object.keys(capabilities).map(kind => [kind, [...native[kind], ...core[kind]]]));
    if (out) writeFileSync(out, `${JSON.stringify(callers, null, 2)}\n`);
    const failures = validate(capabilities, callers, JSON.parse(readFileSync(join(root, "desktop/scripts/capabilities-allowlist.json"), "utf8")));
    if (failures.length) throw new Error(failures.join("\n"));
    console.log(`capabilities: ok (${capabilities.methods.length} methods, ${capabilities.topics.length} topics, ${capabilities.clientRequests.length} client requests)`);
    return callers;
  } finally { rmSync(temp, { recursive: true, force: true }); }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const options = {};
  for (let index = 2; index < process.argv.length; index += 2) {
    const name = process.argv[index].replace(/^--/, "");
    if (!["root", "out", "scanner"].includes(name) || !process.argv[index + 1]) throw new Error(`unknown or incomplete option ${process.argv[index]}`);
    options[name] = resolve(process.argv[index + 1]);
  }
  try { await check(options); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}
