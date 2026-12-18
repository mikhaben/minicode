import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { expect, it } from "vitest";

// D35. Defect: the shared host package reaches for a web API its runtimes don't all provide, and
// its own typecheck misses it because test tooling pulls in the DOM types.
it("the shared host package uses only the web APIs its runtimes provide", () => {
  const root = path.dirname(fileURLToPath(import.meta.url));
  const files = ["index.ts", "pairing/index.ts", "connector/index.ts", "router/index.ts", "../../web-globals.d.ts"].map(file => path.join(root, file));
  const program = ts.createProgram(files, {
    target: ts.ScriptTarget.ES2020, lib: ["lib.es2020.d.ts"], types: [], module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler, strict: true, noEmit: true, skipLibCheck: true, resolveJsonModule: true, allowImportingTsExtensions: true,
  });
  const problems = ts.getPreEmitDiagnostics(program).map(diagnostic =>
    `${path.relative(root, diagnostic.file?.fileName ?? "")}: ${ts.flattenDiagnosticMessageText(diagnostic.messageText, " ")}`);
  expect(program.getSourceFiles().some(file => file.fileName.endsWith("lib.dom.d.ts"))).toBe(false);
  expect(problems).toEqual([]);
});
