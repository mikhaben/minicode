import { parseFrontmatter, skillDocument, unreadHeaderMarkdown } from "../../src/skillDocument";

const blocks = [
  "name: fixture\ndescription: >-\n  First line\n  Second line\n# harness\nmodel: fixture\nallowed-tools: Read, Bash(git add:*, git commit:*)",
  "description: |+\n  First line\n    Indented\n  # kept\n",
  "description: >\n  first\n  second\n\n  next paragraph\n",
  "description: runs on\n  a second line",
  "allowed-tools:\n  - Read\n  - 'Bash(git status:*)'\ntags:\n- mac\n- disk # ignored\ntools: [Grep, \"Glob\"]",
  "name: x\nmetadata:\n  author: Fixture\n  short-description: Synthetic\nlicense: 'Apache ''2'' quotes'\nmodel: \"escaped \\\"quotes\\\" and \\n newline\" # ignored",
  "description: [one, two]\ndisallowed-tools: Write Grep\nuser-invocable: false",
  "description: \"never closed",
  "just a line",
  "meta: {deep: value}",
  "meta:\n  deep:\n    key: value",
  "meta:\n  - one\n  other: mixed",
  "allowed-tools: [Read,\n  Bash(git add:*, git commit:*), Write]",
  "",
];

const documents = ["# No header\n\nBody", "---\nname: unfinished\n# Heading", ...blocks.map(block => `---\n${block}\n---\n\n# Body`), "\ufeff---\r\nname: bom\r\ndescription: Fixture\r\n---\r\nBody"];
const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

export const SKILL_DOCUMENT_VECTORS: Record<string, () => string> = {
  "skill-document/frontmatter": () => vectorFile(blocks.map(source => ({ input: { source }, output: parseFrontmatter(source) ?? null }))),
  "skill-document/document": () => vectorFile(documents.map(text => ({ input: { text }, output: skillDocument(text) }))),
  "skill-document/unread-header": () => vectorFile(["a: 1", "a: ````fixture", "a: `one` and ```two"].map(source => ({ input: { source, body: "Body" }, output: unreadHeaderMarkdown(source, "Body") }))),
};
