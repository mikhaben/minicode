import { describe, expect, it } from "vitest";
import {
  displayPath,
  isEqualOrInside,
  joinPath,
  parentPath,
  pathsEqual,
  plainTextPaths,
  prettyCwd,
  projectForCwd,
  projectKey,
  projectName,
  rebasePath,
  setHomeDir,
  trimSlash,
  resolveWorkspaceFileReference,
  resolveWorkspacePath,
} from "./paths";

describe("workspace file references", () => {
  it.each([
    ["main.ts:12", "/repo", "/repo/main.ts", { line: 12 }],
    ["main.ts:12:3", "/repo", "/repo/main.ts", { line: 12, column: 3 }],
    ["main.ts:12#heading", "/repo", "/repo/main.ts", { line: 12 }],
    [".gitignore:2", "/repo", "/repo/.gitignore", { line: 2 }],
    ["Dockerfile:4", "/repo", "/repo/Dockerfile", { line: 4 }],
    ["src/main.ts:12:3", "/repo", "/repo/src/main.ts", { line: 12, column: 3 }],
    [
      "./docs/My%20Guide.md#L7-L9",
      "/repo",
      "/repo/docs/My Guide.md",
      { line: 7 },
    ],
    [
      "file:///My%20Project/main.ts#L2",
      "/repo",
      "/My Project/main.ts",
      { line: 2 },
    ],
    ["file://localhost/repo/main.ts:2", "/repo", "/repo/main.ts", { line: 2 }],
    ["report%23L2.md", "/repo", "/repo/report#L2.md", undefined],
    ["docs/guide.md#installation", "/repo", "/repo/docs/guide.md", undefined],
    [
      "docs/guide.md#installation:12",
      "/repo",
      "/repo/docs/guide.md",
      undefined,
    ],
    ["report%23L2.md#installation", "/repo", "/repo/report#L2.md", undefined],
    ["progress%done.md", "/repo", "/repo/progress%done.md", undefined],
    ["Dockerfile", "/repo", "/repo/Dockerfile", undefined],
    ["src/main.ts:0", "/repo", "/repo/src/main.ts", undefined],
  ] as const)(
    "resolves %s with its source location",
    (href, cwd, path, navigation) => {
      expect(resolveWorkspaceFileReference(href, cwd)).toEqual({
        path,
        navigation,
      });
    },
  );

  it.each([
    "https://example.com/src/main.ts",
    "//example.com/main.ts",
    "/%2Fhost/share/file.md",
    "/%5Chost/share/file.md",
    "%2f%2fhost/share/file.md:12",
    "%5C%5Chost/share/file.md",
    "\\\\host\\share\\file.md",
    "javascript:../main.ts",
    "javascript:main.ts:12",
    "javascript%3A../main.ts",
    "data:text/html,file.md",
    "mailto:readme@example.com",
    "#section",
  ])("does not turn %s into a local file", (href) => {
    expect(resolveWorkspaceFileReference(href, "/repo")).toBeUndefined();
  });

  it("does not decode a literal percent sequence again in an already-resolved filesystem path", () => {
    const file = resolveWorkspaceFileReference(
      "/repo/progress%2520.md",
      "/repo",
    )!;
    expect(file.path).toBe("/repo/progress%20.md");
    expect(resolveWorkspacePath(file.path, "/repo")).toBe(file.path);
  });

  it("resolves bare file locations without decoding native filesystem names", () => {
    expect(resolveWorkspacePath("main.ts:12:3", "/repo")).toBe("/repo/main.ts");
    expect(resolveWorkspacePath("/%2Fhost/share/file.md", "/repo")).toBe(
      "/%2Fhost/share/file.md",
    );
  });

  it("keeps remote Markdown file links on their machine", () => {
    const cwd = "remote://env/home/dev/repo";
    expect(resolveWorkspaceFileReference("src/app.ts:4", cwd)).toEqual({
      path: "remote://env/home/dev/repo/src/app.ts",
      navigation: { line: 4 },
    });
    expect(resolveWorkspacePath("/home/dev/repo/src/app.ts", cwd)).toBe(
      "remote://env/home/dev/repo/src/app.ts",
    );
    expect(resolveWorkspacePath("~/notes.md", cwd)).toBe(
      "remote://env/home/dev/notes.md",
    );
    expect(resolveWorkspacePath("remote://env/home/dev/repo/src/app.ts", cwd)).toBe(
      "remote://env/home/dev/repo/src/app.ts",
    );
    expect(resolveWorkspacePath("remote://other/repo/app.ts", cwd)).toBeUndefined();
  });

  it.each([
    "file://localhost/%2Fhost/share/file.md",
    "file://localhost/%5Chost/share/file.md",
    "file:////host/share/file.md",
    "file:///%2fhost/share/file.md:12",
    "file://%5C%5Chost/share/file.md",
  ])("rejects a network file URL through either resolver: %s", (href) => {
    expect(resolveWorkspaceFileReference(href, "/repo")).toBeUndefined();
    expect(resolveWorkspacePath(href, "/repo")).toBeUndefined();
  });

  it("expands a leading ~/ to the home directory recognised in cwd, not a path relative to cwd", () => {
    expect(
      resolveWorkspacePath(
        "~/.codex/skills/zuse/SKILL.md",
        "/Users/dev/project",
      ),
    ).toBe("/Users/dev/.codex/skills/zuse/SKILL.md");
    expect(resolveWorkspacePath("~", "/Users/dev/project")).toBe(
      "/Users/dev",
    );
    expect(
      resolveWorkspacePath("~/skills/SKILL.md", "/home/dev/project"),
    ).toBe("/home/dev/skills/SKILL.md");
  });

  it("leaves a ~/ reference unresolved when cwd has no recognisable home directory", () => {
    expect(
      resolveWorkspacePath("~/.codex/skills/zuse/SKILL.md", "/data/project"),
    ).toBeUndefined();
    expect(
      resolveWorkspacePath("~/.codex/skills/zuse/SKILL.md", undefined),
    ).toBeUndefined();
  });

  it("prefers a primed real home directory over inferring one from cwd", () => {
    setHomeDir("/opt/ci-runner-home");
    try {
      expect(
        resolveWorkspacePath("~/.codex/skills/zuse/SKILL.md", "/data/project"),
      ).toBe("/opt/ci-runner-home/.codex/skills/zuse/SKILL.md");
      // Wins even when cwd itself would resolve to a different home - it is
      // the real OS home directory, not a guess.
      expect(
        resolveWorkspacePath("~/notes.md", "/Users/dev/project"),
      ).toBe("/opt/ci-runner-home/notes.md");
    } finally {
      setHomeDir(undefined);
    }
  });

  it("falls back to cwd inference once the primed home directory is cleared", () => {
    setHomeDir("/opt/ci-runner-home");
    setHomeDir(undefined);
    expect(
      resolveWorkspacePath("~/.codex/skills/zuse/SKILL.md", "/data/project"),
    ).toBeUndefined();
  });
});

describe("backslashes", () => {
  it("are part of a POSIX filename, not separators", () => {
    expect(trimSlash("/tmp/a\\b.txt")).toBe("/tmp/a\\b.txt");
    expect(joinPath("/tmp", "a\\b.txt")).toBe("/tmp/a\\b.txt");
    expect(parentPath("/tmp/a\\b.txt")).toBe("/tmp");
    expect(displayPath("repo/src\\a.ts", "repo")).toBe("src\\a.ts");
  });
});

describe("prettyCwd", () => {
  it("collapses macOS and Linux home prefixes", () => {
    expect(prettyCwd("/Users/me")).toBe("~");
    expect(prettyCwd("/Users/me/code")).toBe("~/code");
    expect(prettyCwd("/home/me/code/app/")).toBe("~/code/app");
  });
  it("uses a known home folder before the usual home shapes", () => {
    expect(prettyCwd("/srv/dev/app", "/srv/dev/")).toBe("~/app");
    expect(prettyCwd("/srv/dev", "/srv/dev")).toBe("~");
    expect(prettyCwd("/srv/devops", "/srv/dev")).toBe("/srv/devops");
  });
});

describe("projectKey and projectForCwd", () => {
  it("keys a project on another machine under its remote path", () => {
    expect(projectKey("/home/dev/repo/")).toBe("/home/dev/repo");
    expect(projectKey("/home/dev/repo/", "atlas")).toBe("remote://atlas/home/dev/repo");
  });
  it("finds the project whose folder is the cwd", () => {
    const projects = [{ id: "a", cwd: "/repo/a", name: "a" }, { id: "b", cwd: "/Repo/B", name: "B" }];
    expect(projectForCwd(projects, "/repo/a/")?.id).toBe("a");
    expect(projectForCwd(projects, "/repo/b")).toBeUndefined();
    expect(projectForCwd(projects, "/repo/a/src")).toBeUndefined();
  });
});

describe("parentPath and joinPath", () => {
  it("walks to the root and back down", () => {
    expect(parentPath("/Users/me/code")).toBe("/Users/me");
    expect(parentPath("/Users")).toBe("/");
    expect(parentPath("/")).toBe("/");
    expect(joinPath("/Users/me", "code/app")).toBe("/Users/me/code/app");
    expect(joinPath("/Users/me/code", "..")).toBe("/Users/me");
    expect(joinPath("/", "Users")).toBe("/Users");
  });
});

describe("path relations", () => {
  it("relates a path to the folder it is in", () => {
    expect(isEqualOrInside("/Users/me/app/src", "/Users/me/app/")).toBe(true);
    expect(isEqualOrInside("/Users/me/application", "/Users/me/app")).toBe(false);
    expect(rebasePath("/Users/me/app/src/a.ts", "/Users/me/app", "/x")).toBe("/x/src/a.ts");
    expect(rebasePath("/elsewhere/a.ts", "/Users/me/app", "/x")).toBe("/elsewhere/a.ts");
    expect(displayPath("/Users/me/app/src/a.ts", "/Users/me/app")).toBe("src/a.ts");
    expect(projectName("/Users/me/app/")).toBe("app");
  });

  it("compares paths case-sensitively", () => {
    expect(isEqualOrInside("/users/me/app/src", "/Users/me/app")).toBe(false);
  });
});

describe("trimSlash and pathsEqual", () => {
  it("drops trailing separators and keeps the root", () => {
    expect(trimSlash("/a/b//")).toBe("/a/b");
    expect(trimSlash("/")).toBe("/");
  });

  it("compares through the same key as the path relations", () => {
    expect(pathsEqual("/a/b/", "/a/b")).toBe(true);
    expect(pathsEqual("/a/b", "/a/B")).toBe(false);
  });
});

describe("plainTextPaths", () => {
  const paths = (text: string) => plainTextPaths(text).map(({ start, end }) => text.slice(start, end));

  it.each([
    ["Open /Users/me/site/index.html.", ["/Users/me/site/index.html"]],
    ["See /repo/src/main.ts:12:3, then", ["/repo/src/main.ts:12:3"]],
    ["(/repo/a.md) and /repo/b.md: done", ["/repo/a.md", "/repo/b.md"]],
    ["/repo/a.md\n~/notes/todo.md!", ["/repo/a.md", "~/notes/todo.md"]],
    ["Saved to /Users/me/My\\ Videos/demo.mp4.", ["/Users/me/My\\ Videos/demo.mp4"]],
    ["\"/repo/a b/c.md\"", ["/repo/a"]],
  ])("finds the paths in %j", (text, expected) => {
    expect(paths(text)).toEqual(expected);
  });

  it.each([
    "/tmp and /etc",
    "and/or a/b/c.md",
    "file:///Users/me/a.md",
    "example.com/a/b.md",
    "//host/share/a.md",
    "/repo//a.md",
    "/repo/folder/",
  ])("finds no path in %j", (text) => {
    expect(paths(text)).toEqual([]);
  });
});
