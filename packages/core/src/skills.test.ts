import { describe, expect, it } from "vitest";
import { COMPACT_COMMAND } from "./compact";
import {
  isMarkdownBlockquotePosition,
  mergeCatalog,
  rankSkills,
  replaceSlashToken,
  slashKinds,
  slashTextParts,
  slashTokenAt,
  type Skill,
} from "./skills";

describe("native command composer behavior", () => {
  it("filters commands by alias and inserts their invocation with arguments intact", () => {
    const workflow: Skill = {
      kind: "native",
      source: "pi",
      name: "review",
      invocation: "review",
      description: "Choose agents",
      aliases: ["review"],
    };
    expect(rankSkills([workflow], "review")).toEqual([workflow]);
    const text = "/rev foo";
    expect(
      replaceSlashToken(
        text,
        slashTokenAt(text, 4, true)!,
        workflow.invocation,
      ),
    ).toBe("/review foo");
    expect(slashTokenAt("/Review_Code", 12, true)?.query).toBe("Review_Code");
    expect(slashTokenAt("/Review_Code", 12)).toBeNull();
  });
});

const review: Skill = {
  kind: "file",
  name: "review-pr",
  description: "Review pull requests against team standards.",
  invocation: "review-pr",
  path: "/tmp/.agents/skills/review-pr/SKILL.md",
  scope: "project",
  harnesses: ["codex", "opencode", "pi"],
};

const native: Skill = {
  kind: "file",
  name: "codex-only",
  description: "Codex native helper",
  invocation: "codex-only",
  path: "/tmp/.codex/skills/codex-only/SKILL.md",
  scope: "project",
  harnesses: ["codex"],
};

const piNative: Skill = {
  kind: "native",
  name: "architect",
  description: "Design before implementation.",
  invocation: "skill:architect",
  source: "pi",
};

const piFile: Skill = {
  kind: "file",
  name: "pi-file",
  description: "A file discovered by the existing scanner.",
  invocation: "pi-file",
  path: "/tmp/.pi/skills/pi-file/SKILL.md",
  scope: "project",
  harnesses: ["pi"],
};

describe("slashTokenAt", () => {
  it("reads the /token the cursor is in", () => {
    expect(slashTokenAt("/cre", 4)).toEqual({
      start: 0,
      end: 4,
      query: "cre",
    });
    expect(slashTokenAt("please /rev", 11)).toEqual({
      start: 7,
      end: 11,
      query: "rev",
    });
    expect(slashTokenAt("/skill:arch", 11)).toEqual({
      start: 0,
      end: 11,
      query: "skill:arch",
    });
  });

  it("ignores URLs and paths", () => {
    expect(slashTokenAt("https://example.com", 12)).toBeNull();
    expect(slashTokenAt("/Users/me", 4)).toBeNull();
    expect(slashTokenAt("foo/bar", 4)).toBeNull();
  });

  it("closes after a space", () => {
    expect(slashTokenAt("/review-pr now", 14)).toBeNull();
  });
});

describe("replaceSlashToken", () => {
  it("inserts an exact invocation and a trailing space", () => {
    expect(
      replaceSlashToken(
        "/com",
        { start: 0, end: 4, query: "com" },
        "compact",
      ),
    ).toBe("/compact ");
    expect(
      replaceSlashToken(
        "x /r y",
        { start: 2, end: 4, query: "r" },
        "review-pr",
      ),
    ).toBe("x /review-pr y");
    expect(
      replaceSlashToken(
        "/arch",
        { start: 0, end: 5, query: "arch" },
        "skill:architect",
      ),
    ).toBe("/skill:architect ");
  });
});

describe("mergeCatalog", () => {
  // D238. Defects: a row loses the CLIs that load it, or of two files of one name the kept row
  // drops the other's CLIs, so a skill in two CLIs' folders shows only one badge.
  it("keeps each name's first row with every CLI that loads a row of that name", () => {
    const catalog = mergeCatalog([
      {
        name: "notes",
        description: "home notes",
        path: "/home/.agents/skills/notes/SKILL.md",
        scope: "user",
        harnesses: ["codex", "opencode", "pi"],
      },
      {
        name: "review-pr",
        description: "project review",
        path: "/p/.agents/skills/review-pr/SKILL.md",
        scope: "project",
        harnesses: ["pi", "opencode"],
      },
      {
        name: "review-pr",
        description: "claude review",
        path: "/home/.claude/skills/review-pr/SKILL.md",
        scope: "user",
        harnesses: ["claude", "opencode"],
      },
    ]);
    expect(catalog.map((skill) => skill.kind === "file" && [skill.name, skill.description, skill.harnesses])).toEqual([
      ["notes", "home notes", ["codex", "opencode", "pi"]],
      ["review-pr", "project review", ["claude", "opencode", "pi"]],
    ]);
  });

  // Defect: the catalog drops the limit a truncated list hit, so the picker cannot name it.
  it("keeps a truncated list's limit", () => {
    const skill = { name: "notes", description: "", path: "/home/.agents/skills/notes/SKILL.md", scope: "user" as const, harnesses: ["pi" as const] };
    expect(mergeCatalog([skill], true, 5000)).toMatchObject({ truncated: true, maxSkills: 5000 });
    expect(mergeCatalog([skill], true, null).maxSkills).toBeUndefined();
    expect(mergeCatalog([skill], false, 5000).maxSkills).toBeUndefined();
  });
});

describe("rankSkills", () => {
  it("puts the app's commands first when the query is empty", () => {
    const ranked = rankSkills([native, review, COMPACT_COMMAND], "");
    expect(ranked.map((s) => s.name)).toEqual([
      "compact",
      "codex-only",
      "review-pr",
    ]);
  });

  it("fuzzy-matches names ahead of descriptions", () => {
    const ranked = rankSkills([native, review, COMPACT_COMMAND], "rev");
    expect(ranked[0]?.name).toBe("review-pr");
  });

  // Coordinator (2026-10-13): built-in commands come first, skills after, because skills are many.
  // Defect: a project skill sorted by name ahead of a harness command.
  it("lists the harness's commands before project skills, then global ones", () => {
    const early: Skill = { ...review, name: "aaa-project", invocation: "aaa-project" } as Skill;
    const global: Skill = { ...review, name: "aaa-global", invocation: "aaa-global", scope: "user" } as Skill;
    const ranked = rankSkills([global, early, review, piNative, piFile, COMPACT_COMMAND], "");
    expect(ranked.map((skill) => skill.name)).toEqual([
      "compact",
      "architect",
      "aaa-project",
      "pi-file",
      "review-pr",
      "aaa-global",
    ]);
  });

  it("matches the displayed invocation", () => {
    expect(rankSkills([review, piNative], "skill")).toEqual([piNative]);
    expect(rankSkills([review, piNative], "skill:arch")).toEqual([piNative]);
  });

  it("keeps every Pi result when the composer removes the default cap", () => {
    const rows: Skill[] = Array.from({ length: 75 }, (_, index) => ({
      kind: "native",
      name: `skill-${String(index).padStart(2, "0")}`,
      description: "Pi skill",
      invocation: `skill:skill-${String(index).padStart(2, "0")}`,
      source: "pi",
    }));

    expect(rankSkills(rows, "")).toHaveLength(50);
    expect(rankSkills(rows, "", Number.POSITIVE_INFINITY)).toHaveLength(75);
    expect(
      rankSkills(rows, "skill-74", Number.POSITIVE_INFINITY)[0]?.name,
    ).toBe("skill-74");
  });
});

describe("isMarkdownBlockquotePosition", () => {
  it("recognizes tokens after nested quote markers", () => {
    const text = "plain /one\n> /two\n  >> @file";
    expect(isMarkdownBlockquotePosition(text, text.indexOf("/one"))).toBe(
      false,
    );
    expect(isMarkdownBlockquotePosition(text, text.indexOf("/two"))).toBe(true);
    expect(isMarkdownBlockquotePosition(text, text.indexOf("@file"))).toBe(
      true,
    );
  });
});

describe("slashTextParts", () => {
  const skill = (invocation: string, kind: "file" | "native" = "file"): Skill =>
    kind === "file"
      ? { kind, name: invocation, invocation, description: "", path: `/s/${invocation}/SKILL.md`, scope: "user", harnesses: ["claude"] }
      : { kind, name: invocation, invocation, description: "", source: "pi" };
  const kinds = slashKinds([COMPACT_COMMAND, skill("review-pr"), skill("write-docs"), skill("skill:architect", "native")]);

  it("colors the app's own commands apart from skills, Pi's native skills included", () => {
    expect(slashTextParts("/compact then /review-pr and /skill:architect", kinds)).toEqual([
      { text: "/compact", kind: "command" },
      { text: " then " },
      { text: "/review-pr", kind: "skill" },
      { text: " and " },
      { text: "/skill:architect", kind: "skill" },
    ]);
  });

  it("keeps the first kind of an invocation listed twice", () => {
    expect(slashKinds([COMPACT_COMMAND, skill("compact")]).get("compact")).toBe("command");
  });

  it("leaves unlisted /words, paths and URLs plain", () => {
    expect(slashTextParts("see /not-a-skill in /usr/bin and https://x.dev/compact", kinds)).toEqual([
      { text: "see /not-a-skill in /usr/bin and https://x.dev/compact" },
    ]);
  });

  it("marks a command only as a whole word", () => {
    expect(slashTextParts("/compacted /compact/ /compact", kinds)).toEqual([
      { text: "/compacted /compact/ " },
      { text: "/compact", kind: "command" },
    ]);
  });

  it("ignores tokens inside Markdown blockquotes", () => {
    const text = "/review-pr\n> /write-docs\n  > /review-pr";
    expect(slashTokenAt(text, text.indexOf("/write-docs") + 3)).toBeNull();
    expect(slashTextParts(text, kinds).filter((part) => part.kind).map((part) => part.text)).toEqual(["/review-pr"]);
  });

  it("returns the text whole while nothing is listed", () => {
    expect(slashTextParts("/compact", new Map())).toEqual([{ text: "/compact" }]);
    expect(slashTextParts("", kinds)).toEqual([]);
  });
});
