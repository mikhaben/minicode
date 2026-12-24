import { beforeEach, expect, it } from "vitest";
import { configureHost, host } from "../runtime";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";
import { WORLD } from "./world";

const root = "/Users/demo/code/minicode";
beforeEach(() => configureHost(createMockHost({ scenario: "demo", scheduler: createManualScheduler(), validate: createWireValidator() })));

it("serves every world project and worktree with the required demo file kinds", async () => {
  for (const project of WORLD.demo) {
    for (const cwd of new Set([project.cwd, ...project.worktrees?.map(tree => tree.path) ?? []])) {
      expect(await host.call("files.readText", { path: `${cwd}/src/main.ts` }).then(result => result.content)).toContain('console.log(greet("Minicode"))');
      expect(await host.call("files.listDir", { path: cwd }).then(result => result.entries)).toEqual(expect.arrayContaining([
        { path: `${cwd}/node_modules`, name: "node_modules", ignored: true, isDir: true },
        { path: `${cwd}/README.md`, name: "README.md", ignored: false, isDir: false },
      ]));
      expect((await host.call("files.listProjectFiles", { cwd: cwd }).then(result => result.files))).toEqual([
        "assets/archive.bin", "assets/logo.png", "assets/over-preview-limit.bin", "package.json", "README.md", "src/lib.rs", "src/main.ts",
      ]);
      expect((await host.call("files.listProjectFiles", { cwd: cwd }).then(result => result.files)).find(file => file === "src/main.ts")).toBe("src/main.ts");
    }
  }
  expect((await host.call("files.readBytes", { path: `${root}/assets/logo.png`, purpose: "preview" }).then(result => Uint8Array.from(Buffer.from(result.data, "base64")))).slice(0, 8)).toEqual(new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]));
  expect(await host.call("files.readBytes", { path: `${root}/assets/archive.bin`, purpose: "preview" }).then(result => Uint8Array.from(Buffer.from(result.data, "base64")))).toEqual(new Uint8Array([0, 1, 2, 255]));
  expect(await host.call("files.readBytes", { path: `${root}/assets/archive.bin`, purpose: "attach" }).then(result => result.data)).toBe("AAEC/w==");
  await expect(host.call("files.readBytes", { path: `${root}/assets/over-preview-limit.bin`, purpose: "preview" }).then(result => Uint8Array.from(Buffer.from(result.data, "base64")))).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "max_preview_bytes", max: 26214400, actual: 26214401 } } });
  await expect(host.call("files.readBytes", { path: `${root}/assets/over-preview-limit.bin`, purpose: "attach" }).then(result => result.data)).rejects.toMatchObject({ wire: { limit: { name: "max_attachment_embed_bytes", max: 20971520 } } });
  await expect(host.call("files.readText", { path: `${root}/assets/archive.bin` }).then(result => result.content)).rejects.toMatchObject({ wire: { reason: "binary_file" } });
});

it("reads a preview inside its folder and refuses one outside it", async () => {
  for (const purpose of ["preview", "media"] as const) {
    expect((await host.call("files.readBytes", { path: `${root}/assets/logo.png`, within: root, purpose }).then(result => Uint8Array.from(Buffer.from(result.data, "base64")))).slice(0, 4)).toEqual(new Uint8Array([137, 80, 78, 71]));
    await expect(host.call("files.readBytes", { path: `${root}/assets/logo.png`, within: `${root}/src`, purpose }).then(result => Uint8Array.from(Buffer.from(result.data, "base64")))).rejects.toMatchObject({ wire: { code: "bad_request", reason: "outside_folder" } });
    await expect(host.call("files.readBytes", { path: `${root}/src/../assets/logo.png`, within: `${root}/src`, purpose }).then(result => Uint8Array.from(Buffer.from(result.data, "base64")))).rejects.toMatchObject({ wire: { reason: "outside_folder" } });
  }
});

it("reads large sparse media files past preview limit while keeping purpose and within guards", async () => {
  const path = `${root}/assets/over-preview-limit.bin`;
  const size = 25 * 1024 * 1024 + 1;
  const first = await host.call("files.readBytes", { path, purpose: "media", within: root });
  expect(first).toMatchObject({ offset: 524286, size, eof: false });
  expect(Buffer.from(first.data, "base64").length).toBe(524286);
  const tail = await host.call("files.readBytes", { path, purpose: "media", offset: size - 11, within: root });
  expect(tail).toMatchObject({ offset: size, size, eof: true });
  expect(Buffer.from(tail.data, "base64").length).toBe(11);
  const eof = await host.call("files.readBytes", { path, purpose: "media", offset: size });
  expect(eof).toEqual({ data: "", offset: size, size, eof: true });
  await expect(host.call("files.readBytes", { path, purpose: "media", offset: size + 1 })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "offset_past_end" } });
  await expect(host.call("files.readBytes", { path, purpose: "media", within: `${root}/src` })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "outside_folder" } });
  await expect(host.call("files.readBytes", { path, purpose: "unknown" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "purpose_unknown" } });
});

it("creates nested paths, saves, renames, moves and deletes without changing another project", async () => {
  const path = await host.call("files.create", { parent: root, name: "drafts/nested/notes.md", isDir: false }).then(result => result.path);
  expect(path).toBe(`${root}/drafts/nested/notes.md`);
  expect(await host.call("files.readText", { path: path }).then(result => result.content)).toBe("");
  const before = (await host.call("files.stat", { paths: [path] }).then(result => result.files))[0].mtimeMs!;
  await host.call("files.writeText", { path: path, content: "# Draft\n", expected: "" });
  expect((await host.call("files.stat", { paths: [path] }).then(result => result.files))[0].mtimeMs).toBeGreaterThan(before);
  const renamed = await host.call("files.rename", { path: path, name: "final.md" }).then(result => result.path);
  const moved = await host.call("files.move", { from: renamed, destParent: root }).then(result => result.path);
  expect(moved).toBe(`${root}/final.md`);
  expect(await host.call("files.readText", { path: moved }).then(result => result.content)).toBe("# Draft\n");
  await host.call("files.delete", { path: `${root}/drafts` });
  expect((await host.call("files.listDir", { path: root }).then(result => result.entries)).some(entry => entry.name === "drafts")).toBe(false);
  await host.call("files.delete", { path: moved });
  expect(await host.call("files.stat", { paths: [path, renamed, moved, root] }).then(result => result.files)).toEqual([path, renamed, moved, root].map(path => ({ path })));
  expect(await host.call("files.readText", { path: "/Users/demo/writing/field-notes/README.md" }).then(result => result.content)).toContain("# field-notes");
});

it("surfaces daemon error codes and preserves both files after conflicting saves and renames", async () => {
  await expect(host.call("files.listDir", { path: "relative/path" }).then(result => result.entries)).rejects.toMatchObject({ wire: { code: "bad_request", reason: "path_not_absolute" } });
  await expect(host.call("files.readText", { path: `${root}/missing.ts` }).then(result => result.content)).rejects.toMatchObject({ wire: { code: "not_found" } });
  const path = `${root}/src/main.ts`, expected = await host.call("files.readText", { path: path }).then(result => result.content);
  await host.call("files.writeText", { path: path, content: "external edit\n", expected: expected });
  await expect(host.call("files.writeText", { path: path, content: "stale editor\n", expected: expected })).rejects.toMatchObject({ wire: { code: "conflict", reason: "file_changed" } });
  expect(await host.call("files.readText", { path: path }).then(result => result.content)).toBe("external edit\n");
  await expect(host.call("files.rename", { path: path, name: "lib.rs" }).then(result => result.path)).rejects.toMatchObject({ wire: { code: "conflict", reason: "path_exists" } });
  expect(await host.call("files.readText", { path: `${root}/src/lib.rs` }).then(result => result.content)).toContain("pub fn greeting");
  expect(await host.call("files.readText", { path: path }).then(result => result.content)).toBe("external edit\n");
  expect((await host.call("files.stat", { paths: Array(64).fill(path) })).files).toHaveLength(64);
  await expect(host.call("files.stat", { paths: Array(65).fill(path) })).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "max_stat_files", max: 64, actual: 65 } } });
  await expect(host.call("files.listDir", { path: "/repo" }, { env: "missing" })).rejects.toMatchObject({ wire: { code: "not_found", reason: "unknown_environment" } });
});

it("copies with free names and command replay, and renames a project folder", async () => {
  const source = `${root}/src/main.ts`;
  expect(await host.call("files.copy", { from: source, destParent: `${root}/src` }).then(result => result.path)).toBe(`${root}/src/main copy.ts`);
  expect(await host.call("files.copy", { from: source, destParent: `${root}/src` }).then(result => result.path)).toBe(`${root}/src/main copy 2.ts`);
  const args = { from: source, destParent: root }, options = { commandId: "copy-once" };
  expect(await host.call("files.copy", args, options)).toEqual({ path: `${root}/main.ts` });
  expect(await host.call("files.copy", args, options)).toEqual({ path: `${root}/main.ts` });
  expect((await host.call("files.listDir", { path: root }).then(result => result.entries)).filter(file => file.name.startsWith("main")).map(file => file.name)).toEqual(["main.ts"]);
  await expect(host.call("files.copy", { from: `${root}/src`, destParent: `${root}/src` }).then(result => result.path)).rejects.toMatchObject({ wire: { reason: "into_itself" } });
  await host.call("files.rename", { path: root, name: "minicode-renamed" }).then(result => result.path);
  expect((await host.call("files.listProjectFiles", { cwd: "/Users/demo/code/minicode-renamed" }).then(result => result.files)).some(file => file.startsWith("node_modules/"))).toBe(false);
});

it("serves advancing byte chunks across a UTF-8 boundary and inspects sizes", async () => {
  const path = `${root}/bytes.txt`, content = "x".repeat(524285) + "é-end";
  await host.call("files.writeText", { path, content });
  for (const purpose of ["preview", "attach", "media"] as const) {
    const first = await host.call("files.readBytes", { path, purpose });
    expect(first).toMatchObject({ offset: 524286, eof: false, size: 524291 });
    const second = await host.call("files.readBytes", { path, purpose, offset: first.offset });
    expect(second).toMatchObject({ offset: 524291, eof: true, size: 524291 });
    expect(first.data + second.data).toBe(Buffer.from(content).toString("base64"));
  }
  await host.call("files.writeText", { path, content: "é".repeat(101) + "\r\nnext\n" });
  expect((await host.call("files.inspect", { paths: [path, root, `${root}/absent`] })).files).toEqual([
    { path, name: "bytes.txt", size: 209, isDir: false }, { path: root, name: "minicode", size: 0, isDir: true },
  ]);
});

it("directory listings and stat revisions observe writes without client caches", async () => {
  const path = `${root}/new.txt`;
  expect((await host.call("files.listProjectFiles", { cwd: root })).files).not.toContain("new.txt");
  await host.call("files.create", { parent: root, name: "new.txt", isDir: false });
  expect((await host.call("files.listDir", { path: root })).entries.some(file => file.path === path)).toBe(true);
  expect((await host.call("files.listProjectFiles", { cwd: root })).files).toContain("new.txt");
  const before = (await host.call("files.stat", { paths: [path] })).files[0].mtimeMs!;
  await host.call("files.writeText", { path, content: "updated" });
  expect((await host.call("files.stat", { paths: [path] })).files[0].mtimeMs).toBeGreaterThan(before);
});

it("uses isolated scenario trees and returns a visible 500-folder browse cap", async () => {
  configureHost(createMockHost({ scenario: "empty", scheduler: createManualScheduler(), validate: createWireValidator() }));
  expect(await host.call("projects.browse", {})).toEqual({ path: "/Users/demo", parent: "/Users", entries: [], truncated: false });
  expect((await host.call("projects.browse", { path: "" })).path).toBe("/Users/demo");
  await expect(host.call("files.listDir", { path: root }).then(result => result.entries)).rejects.toMatchObject({ wire: { code: "not_found" } });
  configureHost(createMockHost({ scenario: "stress", scheduler: createManualScheduler(), validate: createWireValidator() }));
  for (const project of WORLD.stress) for (const cwd of new Set([project.cwd, ...project.worktrees?.map(tree => tree.path) ?? []])) {
    const files = await host.call("files.listProjectFiles", { cwd: cwd }).then(result => result.files);
    expect(files).toHaveLength(2000);
    expect(files.some(file => file.includes("without-shortening-the-real-path"))).toBe(true);
  }
  await host.call("files.create", { parent: root, name: "folders", isDir: true }).then(result => result.path);
  for (let i = 0; i < 501; i++) await host.call("files.create", { parent: `${root}/folders`, name: `folder-${i}`, isDir: true }).then(result => result.path);
  const browse = await host.call("projects.browse", { path: `${root}/folders` });
  expect(browse.truncated).toBe(true);
  expect(browse.entries).toHaveLength(500);
  expect(browse.entries?.[0].name).toBe("folder-0");
  expect(browse.entries?.[499].name).toBe("folder-98");
});
