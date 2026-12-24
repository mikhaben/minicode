import type { FileNode, FileTree } from "../fileWorld";
import { encodeBase64 } from "../base64";
import type { MockContext, MockDomain } from "../state";
import { localWorld } from "../worldDescriptor";
import { fileWorld } from "../fileWorld";
import { checkLimit } from "../../errors";
import type { DirEntry } from "@minicode/protocol";
import type { GitVersion } from "../gitWorld";

declare module "../state" {
  interface MockSlices { files: { environments: Record<string, FileTree>; revision: number } }
}
const parent = (path: string) => path.slice(0, path.lastIndexOf("/")) || "/";
const name = (path: string) => path.split("/").pop() || "/";
const inside = (path: string, root: string) => path === root || path.startsWith(`${root === "/" ? "" : root}/`);
function tree(ctx: MockContext) { return ctx.slice("files").environments[ctx.env ?? "local"]; }
function path(ctx: MockContext, input: string): string {
  if (!input || input.includes("\0")) ctx.fail("bad_request", "path_invalid", "Path must not be empty or contain NUL");
  const expanded = input === "~" ? ctx.world.home : input.startsWith("~/") ? ctx.world.home + input.slice(1) : input;
  if (!expanded.startsWith("/")) ctx.fail("bad_request", "path_not_absolute", `Path must be absolute: ${input}`);
  const parts: string[] = [];
  for (const part of expanded.split("/")) {
    if (part === "..") parts.pop();
    else if (part && part !== ".") parts.push(part);
  }
  return "/" + parts.join("/");
}
function node(ctx: MockContext, value: string): FileNode {
  const found = tree(ctx)[value];
  if (!found) ctx.fail("not_found", undefined, `Path not found: ${value}`);
  return found;
}
function directory(ctx: MockContext, value: string) {
  const found = node(ctx, value);
  if (found.kind !== "directory") ctx.fail("bad_request", "not_a_directory", `Not a directory: ${value}`);
  return found;
}
function file(ctx: MockContext, value: string) {
  const found = node(ctx, value);
  if (found.kind === "directory") ctx.fail("bad_request", "not_a_file", `Not a file: ${value}`);
  return found;
}
function size(found: FileNode) {
  return found.kind === "directory" ? 0 : found.kind === "binary" ? found.size : new TextEncoder().encode(found.content).length;
}
function text(ctx: MockContext, found: FileNode): string {
  if (found.kind !== "text" || found.content.includes("\0")) ctx.fail("bad_request", "binary_file", "File contains binary data");
  return found.content;
}
function tick(ctx: MockContext) {
  const state = ctx.slice("files");
  // Advance by a millisecond even when the manual clock is stationary, so polls observe writes.
  state.revision = Math.max(state.revision + 1, ctx.scheduler.now());
  return state.revision;
}
function target(ctx: MockContext, root: string, input: string) {
  if (!input || input.startsWith("/") || /[\\\0]/.test(input) || input.split("/").some((part) => !part || part === "." || part === ".."))
    ctx.fail("bad_request", "name_invalid", `Invalid name: ${input}`);
  return `${root === "/" ? "" : root}/${input}`;
}
function available(ctx: MockContext, value: string) {
  if (tree(ctx)[value]) ctx.fail("conflict", "path_exists", `Path already exists: ${value}`);
}
function mkdirs(ctx: MockContext, value: string) {
  if (tree(ctx)[value]) { directory(ctx, value); return; }
  mkdirs(ctx, parent(value));
  tree(ctx)[value] = { kind: "directory", mtimeMs: tick(ctx),
    entry: { path: value, name: name(value), isDir: true, ignored: tree(ctx)[parent(value)].entry.ignored } };
}
export function writeFile(ctx: MockContext, value: string, version?: GitVersion, entry?: DirEntry) {
  const files = tree(ctx);
  if (!version) { delete files[value]; tick(ctx); return; }
  const parents: string[] = [];
  let directory = parent(value);
  while (!files[directory]) { parents.push(directory); directory = parent(directory); }
  for (const path of parents.reverse()) files[path] = { kind: "directory", mtimeMs: tick(ctx),
    entry: { path, name: path.split("/").pop()!, isDir: true, ignored: false } };
  files[value] = { ...structuredClone(version), mtimeMs: tick(ctx),
    entry: entry ?? { path: value, name: value.split("/").pop()!, isDir: false, ignored: false } };
}
function transfer(ctx: MockContext, from: string, to: string, copy: boolean) {
  const source = node(ctx, from);
  if (from === to && !copy) return { path: from };
  if (source.kind === "directory" && inside(to, from)) ctx.fail("bad_request", "into_itself", `Cannot put ${from} inside itself`);
  available(ctx, to);
  directory(ctx, parent(to));
  const members = Object.entries(tree(ctx)).filter(([value]) => inside(value, from));
  for (const [value, original] of members) {
    const destination = to + value.slice(from.length);
    const moved = structuredClone(original);
    moved.entry = { ...moved.entry, path: destination, name: name(destination),
      ignored: destination.split("/").includes("node_modules") || tree(ctx)[parent(destination)].entry.ignored };
    moved.mtimeMs = tick(ctx);
    tree(ctx)[destination] = moved;
    if (!copy) delete tree(ctx)[value];
  }
  return { path: to };
}
const children = (ctx: MockContext, value: string) => Object.values(tree(ctx)).filter((found) => found.entry.path !== value && parent(found.entry.path) === value);
const ordered = (a: FileNode, b: FileNode) => Number(b.entry.isDir) - Number(a.entry.isDir) || a.entry.name.localeCompare(b.entry.name, "en", { numeric: true });

export function listProjectFiles(ctx: MockContext, input: string) {
  const root = path(ctx, input); directory(ctx, root);
  if ([ctx.world.home, "/", "/System", "/Library", "/usr", "/bin", "/sbin", "/etc", "/var"].includes(root)) return { root, files: [], truncated: false };
  const files = Object.values(tree(ctx)).filter((found) => found.kind !== "directory" && inside(found.entry.path, root) && !found.entry.ignored && found.entry.name !== ".DS_Store")
    .map((found) => found.entry.path.slice(root.length + 1)).sort((a, b) => a.localeCompare(b, "en", { numeric: true }));
  // workspace.rs: max_project_files=20,000 returns a visible truncated result.
  return { root, files: files.slice(0, 20000), truncated: files.length > 20000 };
}

const READ_LIMITS = {
  preview: { name: "max_preview_bytes", max: 25 * 1024 * 1024 },
  attach: { name: "max_attachment_embed_bytes", max: 20 * 1024 * 1024 },
  media: { name: "max_media_bytes", max: 256 * 1024 * 1024 },
} as const;

export const filesDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ files: { environments: { [world.environmentId === "mock-local" ? "local" : world.environmentId]: structuredClone(fileWorld(scenario, world)) }, revision: 0 } }),
  topics: {},
  methods: {
    "files.listDir": (ctx, params) => {
      const root = path(ctx, params.path); directory(ctx, root);
      return { entries: children(ctx, root).filter((found) => found.entry.name !== ".DS_Store").sort(ordered).map((found) => ({ ...found.entry })) };
    },
    "files.listProjectFiles": (ctx, params) => listProjectFiles(ctx, params.cwd),
    "files.readText": (ctx, params) => {
      const found = file(ctx, path(ctx, params.path)); checkLimit("max_text_file_bytes", 8 * 1024 * 1024, size(found));
      return { content: text(ctx, found) };
    },
    "files.readBytes": (ctx, params) => {
      const found = file(ctx, path(ctx, params.path));
      // files/read.rs `inside`: the mock world has no links, so the paths compare as written.
      if (params.within != null && !inside(found.entry.path, path(ctx, params.within)))
        ctx.fail("bad_request", "outside_folder", `${found.entry.path} is outside ${params.within}`);
      const limit = params.purpose === "preview" || params.purpose === "attach" || params.purpose === "media"
        ? READ_LIMITS[params.purpose]
        : undefined;
      if (!limit) return ctx.fail("bad_request", "purpose_unknown", `Unknown read purpose: ${params.purpose}`);
      const total = size(found);
      checkLimit(limit.name, limit.max, total);
      const offset = params.offset ?? 0;
      if (offset > total) ctx.fail("bad_request", "offset_past_end", `Offset ${offset} is past file size ${total}`);
      const remaining = total - offset;
      // workspace.rs: chunks are at most 512 KiB and non-final chunks a multiple of three.
      const end = remaining <= 524288 ? total : offset + 524286;
      const chunk = found.kind === "text"
        ? new TextEncoder().encode(found.content).subarray(offset, end)
        : end <= found.bytes.length
          ? found.bytes.slice(offset, end)
          : (() => {
              const page = new Uint8Array(end - offset);
              if (offset < found.bytes.length) page.set(found.bytes.slice(offset, Math.min(end, found.bytes.length)));
              return page;
            })();
      return { data: encodeBase64(chunk), offset: end, size: total, eof: end === total };
    },
    "files.stat": (ctx, params) => {
      checkLimit("max_stat_files", 64, params.paths.length);
      return { files: params.paths.map((input) => {
        const found = tree(ctx)[path(ctx, input)];
        return { path: input, ...(found && found.kind !== "directory" ? { mtimeMs: found.mtimeMs } : {}) };
      }) };
    },
    "files.inspect": (ctx, params) => ({ files: params.paths.flatMap((input) => {
      const found = tree(ctx)[path(ctx, input)];
      return found ? [{ path: input, name: found.entry.name, isDir: found.kind === "directory", size: size(found) }] : [];
    }) }),
    "files.writeText": (ctx, params) => {
      const value = path(ctx, params.path), found = tree(ctx)[value];
      checkLimit("max_text_file_bytes", 8 * 1024 * 1024, new TextEncoder().encode(params.content).length);
      if (found?.kind === "directory") ctx.fail("bad_request", "is_directory", `Cannot write a directory: ${value}`);
      if (params.expected != null && (!found || found.kind !== "text" || found.content !== params.expected)) ctx.fail("conflict", "file_changed", `File changed since it was read: ${value}. Reload before saving.`);
      directory(ctx, parent(value));
      writeFile(ctx, value, { kind: "text", content: params.content }, found?.entry ?? { path: value, name: name(value), isDir: false, ignored: tree(ctx)[parent(value)].entry.ignored });
      return { path: value };
    },
    "files.create": (ctx, params) => {
      const root = path(ctx, params.parent); directory(ctx, root);
      const value = target(ctx, root, params.name); available(ctx, value); mkdirs(ctx, parent(value));
      if (params.isDir) mkdirs(ctx, value);
      else writeFile(ctx, value, { kind: "text", content: "" }, { path: value, name: name(value), isDir: false, ignored: tree(ctx)[parent(value)].entry.ignored });
      return { path: value };
    },
    "files.rename": (ctx, params) => {
      const from = path(ctx, params.path); node(ctx, from);
      const to = target(ctx, parent(from), params.name);
      if (inside(to, from) && to !== from) ctx.fail("bad_request", "into_itself", `Cannot rename ${from} inside itself`);
      if (to !== from) { available(ctx, to); mkdirs(ctx, parent(to)); }
      return transfer(ctx, from, to, false);
    },
    "files.copy": (ctx, params) => {
      const from = path(ctx, params.from), root = path(ctx, params.destParent); node(ctx, from); directory(ctx, root);
      if (node(ctx, from).kind === "directory" && inside(root, from)) ctx.fail("bad_request", "into_itself", `Cannot copy ${from} inside itself`);
      const filename = name(from), dot = filename.lastIndexOf("."), hasExtension = node(ctx, from).kind !== "directory" && dot > 0;
      const stem = hasExtension ? filename.slice(0, dot) : filename, extension = hasExtension ? filename.slice(dot) : "";
      let to = target(ctx, root, filename), index = 1;
      while (tree(ctx)[to]) { to = target(ctx, root, `${stem} copy${index === 1 ? "" : ` ${index}`}${extension}`); index++; }
      return transfer(ctx, from, to, true);
    },
    "files.move": (ctx, params) => {
      const from = path(ctx, params.from), root = path(ctx, params.destParent); directory(ctx, root);
      return transfer(ctx, from, target(ctx, root, name(from)), false);
    },
    "files.delete": (ctx, params) => {
      const value = path(ctx, params.path); node(ctx, value);
      for (const member of Object.keys(tree(ctx))) if (inside(member, value)) delete tree(ctx)[member];
      tick(ctx); return { path: value };
    },
    "projects.browse": (ctx, params) => {
      const input = params.path?.trim() ? params.path : ctx.world.home;
      checkLimit("browse_path_chars", 4096, [...input].length);
      const value = path(ctx, input); directory(ctx, value);
      const entries = children(ctx, value).filter((found) => found.kind === "directory").sort((a, b) => {
        const left = a.entry.name, right = b.entry.name;
        const lowerLeft = left.toLowerCase(), lowerRight = right.toLowerCase();
        return lowerLeft < lowerRight ? -1 : lowerLeft > lowerRight ? 1 : left < right ? -1 : left > right ? 1 : 0;
      });
      return { path: value, parent: value === "/" ? null : parent(value), truncated: entries.length > 500,
        entries: entries.slice(0, 500).map((found) => ({ name: found.entry.name, path: found.entry.path })) };
    },
  },
} satisfies MockDomain;
