import type { Command } from "@minicode/protocol";
import { type AppCommand, commandsAsSkills, rankSkills, replaceSlashToken } from "../../src/skills";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const file = (name: string, scope: "project" | "user", description = ""): Command => ({
  name, description, invocation: name, source: "claude", kind: "file", path: `/skills/${name}/SKILL.md`, scope,
});
const native = (name: string, description = "", inputHint?: string): Command => ({
  name, description, invocation: name, source: "pi", kind: "native", ...(inputHint ? { inputHint } : {}),
});
const app = (name: string, description = ""): Omit<AppCommand, "kind" | "source"> => ({ name, invocation: name, description });

const CATALOG = {
  app: [app("draft", "Save this message without starting the agent."), app("mcp", "Tag an MCP server"), app("compact", "Compact the conversation")],
  commands: [
    file("review", "user", "Review the current diff"),
    file("deploy", "project", "Ship to production"),
    file("Zebra", "user", "Sorted by name"),
    file("alpha", "project", "first in its scope"),
    native("model", "Switch the model", "<id>"),
    native("compact-now", "Compact now"),
  ],
};

const RANK_INPUTS = [
  { ...CATALOG, query: "", limit: null },
  { ...CATALOG, query: "", limit: 3 },
  { ...CATALOG, query: "  ", limit: null },
  { ...CATALOG, query: "dep", limit: null },
  { ...CATALOG, query: "comp", limit: null },
  { ...CATALOG, query: "production", limit: null },
  { ...CATALOG, query: "DIFF", limit: null },
  { ...CATALOG, query: "zz", limit: null },
  { ...CATALOG, query: "a", limit: 2 },
];

const REPLACE_INPUTS = [
  { text: "/re", token: { start: 0, end: 3, query: "re" }, name: "review" },
  { text: "/re now", token: { start: 0, end: 3, query: "re" }, name: "review" },
  { text: "please /de\nthen", token: { start: 7, end: 10, query: "de" }, name: "deploy" },
  { text: "é /m", token: { start: 2, end: 4, query: "m" }, name: "model" },
  { text: "😀 /co rest", token: { start: 3, end: 6, query: "co" }, name: "compact" },
];

export const SKILL_VECTORS: Record<string, () => string> = {
  "skills/rank": () =>
    vectorFile(RANK_INPUTS.map((input) => {
      const skills = [
        ...input.app.map((command): AppCommand => ({ kind: "app", source: "monocode", ...command })),
        ...commandsAsSkills(input.commands),
      ];
      const ranked = input.limit == null ? rankSkills(skills, input.query) : rankSkills(skills, input.query, input.limit);
      return { input, output: ranked.map((skill) => skill.invocation) };
    })),
  "skills/replace-slash-token": () =>
    vectorFile(REPLACE_INPUTS.map((input) => ({ input, output: replaceSlashToken(input.text, input.token, input.name) }))),
};
