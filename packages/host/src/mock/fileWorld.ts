import type { DirEntry } from "@minicode/protocol";
import type { ScenarioName } from "./scenario";
import { fixtureSource, wire } from "./wire";
import { localWorld, type FixtureWorld } from "./worldDescriptor";
import { encodeBase64 } from "./base64";

type Entry = { entry: DirEntry; mtimeMs: number };
export type FileNode = Entry & (
  | { kind: "directory" }
  | { kind: "text"; content: string }
  | { kind: "binary"; bytes: number[]; size: number }
);
export type FileTree = Record<string, FileNode>;

const templates = new WeakMap<FixtureWorld["projects"], Map<ScenarioName, FileTree>>();
export function fileWorld(scenario: ScenarioName, world: FixtureWorld = localWorld(scenario)): FileTree {
  let scenarios = templates.get(world.projects);
  if (!scenarios) { scenarios = new Map(); templates.set(world.projects, scenarios); }
  const existing = scenarios.get(scenario);
  if (existing) return existing;
  const file = fixtureSource();
  const tree: FileTree = {};
  function directory(path: string, ignored = false) {
    if (tree[path]) return;
    const parent = path.slice(0, path.lastIndexOf("/")) || "/";
    if (path !== "/") directory(parent);
    tree[path] = { kind: "directory", mtimeMs: 0,
      entry: wire("DirEntry", { name: path.split("/").pop() || "/", path, isDir: true, ignored }, file) };
  }
  function text(path: string, content: string, ignored = false) {
    directory(path.slice(0, path.lastIndexOf("/")));
    tree[path] = { kind: "text", content: wire("FileText", { content }, file).content, mtimeMs: 0,
      entry: wire("DirEntry", { name: path.split("/").pop()!, path, isDir: false, ignored }, file) };
  }
  function binary(path: string, bytes: number[], size = bytes.length) {
    directory(path.slice(0, path.lastIndexOf("/")));
    wire("FileBytes", { data: encodeBase64(bytes), offset: bytes.length, size: bytes.length, eof: true }, file);
    tree[path] = { kind: "binary", bytes, size, mtimeMs: 0,
      entry: wire("DirEntry", { name: path.split("/").pop()!, path, isDir: false, ignored: false }, file) };
  }
  directory(world.home);
  for (const project of world.projects) {
    const roots = new Set([project.cwd, ...project.worktrees?.map((tree) => tree.path) ?? []]);
    for (const root of roots) {
      text(`${root}/README.md`, `# ${project.name}\n\nA local workspace for ${project.name}.\n\n## Development\n\nRun the checks before saving your work.\n`);
      text(`${root}/src/main.ts`, 'export function greet(name: string): string {\n  return `Hello, ${name}!`;\n}\n\nconsole.log(greet("Minicode"));\n');
      text(`${root}/src/lib.rs`, 'pub fn greeting() -> &\'static str {\n    "Hello, Minicode!"\n}\n');
      text(`${root}/package.json`, JSON.stringify({ name: project.name, private: true }, null, 2) + "\n");
      // A 1-by-1 PNG. The preview uses bytes, not the file extension.
      binary(`${root}/assets/logo.png`, [137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,4,0,0,0,181,28,12,2,0,0,0,11,73,68,65,84,120,218,99,252,255,31,0,3,3,2,0,239,162,167,91,0,0,0,0,73,69,78,68,174,66,96,130]);
      binary(`${root}/assets/archive.bin`, [0, 1, 2, 255]);
      // workspace.rs: max_preview_bytes is 25 MiB. This sparse fixture exercises its refusal.
      binary(`${root}/assets/over-preview-limit.bin`, [0], 25 * 1024 * 1024 + 1);
      directory(`${root}/node_modules`, true);
      text(`${root}/node_modules/cache.txt`, "ignored dependency\n", true);
      if (scenario === "stress") {
        // Task 2.2 requires 2,000 indexed files, including the seven demo files.
        for (let i = 0; i < 1993; i++) {
          const name = i === 0 ? "a-file-name-that-runs-past-the-sidebar-and-the-tab-title-without-shortening-the-real-path.ts" : `module-${i}.ts`;
          text(`${root}/generated/${name}`, `export const value = ${i};\n`);
        }
      }
    }
  }
  scenarios.set(scenario, tree);
  return tree;
}
