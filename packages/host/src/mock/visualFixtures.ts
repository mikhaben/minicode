import type { Component, HostSession, KnownBlock } from "@minicode/protocol";
import type { FixtureWorld } from "./worldDescriptor";

type Visual = Extract<KnownBlock, { role: "visual" }>;

const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DATES = Array.from({ length: 14 }, (_, day) => `Nov ${day + 1}`);
const CONTEXT = [12, 18, 26, 31, 40, 52, 61, 70, 77, 85, 96, 104, 113, 121, 132, 140, 151, 158, 166, 171, 179, 186, 190, 194, 196, 62, 70, 81, 88, 97];

const frames: Component = {
  kind: "chart", type: "bar", title: "Frame time by screen", labels: ["Feed", "Sidebar", "Diff", "Terminal", "Settings", "Files"],
  series: [{ name: "p95", values: [9.6, 4.9, 14.2, 11.8, 4.1, 7.9] }], unit: "ms", reference: { value: 8.3, label: "8.3 ms budget" },
};
const bundles: Component = {
  kind: "chart", type: "bar", title: "Bundle size by entry", labels: ["main", "settings", "diff-viewer", "terminal", "markdown"], unit: "KB",
  series: [{ name: "Before", color: "violet", values: [812, 214, 486, 362, 298] }, { name: "After", color: "accent", values: [655, 208, 301, 359, 196] }],
};
const tokens: Component = {
  kind: "chart", type: "bar", stacked: true, title: "Tokens per day", labels: DAYS,
  series: [
    { name: "Cached", values: [1240, 1610, 1385, 2050, 1820, 610, 480].map(value => value * 1000) },
    { name: "Input", values: [182, 240, 205, 310, 268, 96, 74].map(value => value * 1000) },
    { name: "Output", values: [41, 58, 47, 72, 63, 22, 15].map(value => value * 1000) },
  ],
};
const slowest: Component = {
  kind: "chart", type: "horizontalBar", title: "Slowest tests", unit: "s",
  labels: ["replay::composer_jump_baselines", "service_install::launchd_plist_roundtrip", "vectors::settings_merge", "daemon_start::reconnects_after_sleep", "pairing::qr_link_expires", "markdown::mermaid_large_flowchart"],
  series: [{ name: "Duration", values: [48.2, 31.7, 27.4, 24.9, 18.3, 15.6] }],
};
const suites: Component = {
  kind: "chart", type: "line", title: "Gate time by suite", labels: DATES, unit: "min",
  series: [
    { name: "Native gate", values: [11.2, 11.5, 11.1, 12.4, 11.8, 11.0, 10.7, 10.9, 10.2, 9.8, 9.9, 9.6, 9.4, 9.1] },
    { name: "pnpm check", values: [7.9, 8.1, 7.6, 7.8, 8.4, 7.7, 7.2, 6.9, 7.1, 6.8, 6.6, 6.7, 6.4, 6.2] },
    { name: "Backend xtask", values: [4.1, 4.2, 4.0, 4.3, 4.1, 4.4, 4.2, 4.0, 4.1, 4.3, 4.0, 3.9, 4.1, 4.0] },
  ],
};
const context: Component = {
  kind: "chart", type: "area", title: "Context window this session", labels: CONTEXT.map((_, turn) => `Turn ${turn + 1}`), unit: "K",
  series: [{ name: "Context", values: CONTEXT }], reference: { value: 200, label: "200K limit" },
};
const bundle: Component = {
  kind: "chart", type: "donut", title: "What is in the 4.82 MB app bundle", unit: "MB", labels: ["GPUI and vendor", "App code", "Fonts and icons", "Syntax grammars"],
  series: [{ name: "Total", values: [2.41, 1.12, 0.86, 0.43] }],
};
const gate: Component = {
  kind: "stats", tiles: [
    { label: "Gate time", value: "6m 12s", delta: "-48s vs main", trend: "down", upIsGood: false, spark: [7.1, 6.8, 6.9, 6.2, 6.4, 6.2] },
    { label: "Frame p95", value: "9.6 ms", delta: "+1.2 ms", trend: "up", upIsGood: false, spark: [8.1, 8.4, 8.2, 9.0, 9.6] },
    { label: "Cache hits", value: "92%", color: "green", delta: "+4 pts", trend: "up" },
    { label: "Flaky tests", value: "3", delta: "no change", trend: "flat" },
  ],
};
const limits: Component = {
  kind: "meters", title: "Context and limits", meters: [
    { label: "Context window", value: 142, max: 200, text: "142K of 200K", mark: 160 },
    { label: "Weekly usage", value: 71, max: 100, color: "blue" },
    { label: "Disk for worktrees", value: 96, max: 100, mark: 90, color: "green" },
    { label: "Five-hour window", value: 212, max: 200, text: "212 of 200 messages" },
  ],
};
const callouts: Component[] = [
  { kind: "callout", tone: "note", text: "The feed keeps 8.3 ms per frame on every screen but Diff and Terminal." },
  { kind: "callout", tone: "warning", text: "Diff measured 14.2 ms at p95; long hunks wrap twice." },
  { kind: "callout", tone: "error", text: "Terminal dropped 6 frames in a row while resizing." },
];
const ARCHITECTURE = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 180">
<rect x="20" y="60" width="150" height="56" rx="10" fill="var(--surface)" stroke="var(--hairline)"/>
<text x="95" y="93" text-anchor="middle" font-size="14" fill="var(--text)">Desktop</text>
<rect x="245" y="60" width="150" height="56" rx="10" fill="var(--surface)" stroke="var(--accent)" stroke-width="1.5"/>
<text x="320" y="93" text-anchor="middle" font-size="14" fill="var(--text)">Daemon</text>
<rect x="470" y="20" width="150" height="56" rx="10" fill="var(--surface)" stroke="var(--hairline)"/>
<text x="545" y="53" text-anchor="middle" font-size="14" fill="var(--text)">Harness</text>
<rect x="470" y="104" width="150" height="56" rx="10" fill="var(--surface)" stroke="var(--green)"/>
<text x="545" y="137" text-anchor="middle" font-size="14" fill="var(--text)">Store</text>
<path d="M170 88 H245 M395 80 L470 52 M395 96 L470 128" stroke="var(--muted)" stroke-width="1.25" fill="none"/>
</svg>`;
const visual = (id: string, title: string, blocks: Component[]): Visual => ({ id, role: "visual", title, revision: 1, blocks });
const fence = (code: string) => `\`\`\`mermaid\n${code}\n\`\`\``;

const SHOWN: [string, string, Component[]][] = [
  ["stats", "Gate summary", [gate]],
  ["meters", "Limits", [limits]],
  ["bar", "Frame time", [frames]],
  ["grouped", "Bundles", [bundles]],
  ["stacked", "Tokens", [tokens]],
  ["horizontal", "Slowest tests", [slowest]],
  ["line", "Suites", [suites]],
  ["area", "Context", [context]],
  ["donut", "Bundle", [bundle]],
  ["callouts", "Frame budget", callouts],
  ["svg", "Architecture", [{ kind: "svg", title: "How a prompt travels", svg: ARCHITECTURE }]],
  ["row", "Limits and bundle", [{ kind: "row", blocks: [limits, bundle] }]],
  ["unknown", "From a newer daemon", [{ kind: "table", rows: [] }, { kind: "chart", type: "scatter", labels: ["a"], series: [{ name: "s", values: [1] }] }]],
  ["empty", "No frames yet", [{ kind: "chart", type: "bar", title: "Frame time by screen", labels: ["Feed"], series: [{ name: "p95", values: [] }] }]],
];

const MERMAID: [string, string][] = [
  ["flowchart", "flowchart LR\n  prompt[Prompt] --> daemon{Daemon ready?}\n  daemon -->|yes| harness[Harness turn]\n  daemon -->|no| queue[Queue it]\n  harness --> reply([Reply])"],
  ["sequence", "sequenceDiagram\n  participant App\n  participant Daemon\n  participant Harness\n  App->>Daemon: sessions.send\n  Daemon->>Harness: start turn\n  Harness-->>Daemon: reply\n  Note over Daemon: stores the block\n  Daemon-->>App: session delta"],
  ["state", "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Running: send\n  Running --> Waiting: approval\n  Waiting --> Running: allow\n  Running --> Idle: done"],
];

export function visualSessions(world: FixtureWorld): HostSession[] {
  const project = world.projects[0];
  if (!project) return [];
  const session = (id: string, title: string, blocks: KnownBlock[], index: number): HostSession => ({
    app: "minicode", projectId: project.id, revision: 1, status: "idle", createdAt: 1791460700000 - index, updatedAt: 1791460700000 - index, seenAt: 1791460700000,
    session: { id, cwd: project.cwd, harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", title, blocks },
  });
  const ask = (id: string, text: string): KnownBlock => ({ id: `${id}-ask`, role: "user", text, turn: { runId: `run-${id}`, state: "settled" } });
  const drawn = SHOWN.map(([name, title, blocks], index) => session(`visual-${name}`, title, [
    ask(`visual-${name}`, `Show me ${title.toLowerCase()}`),
    { id: `visual-${name}-lead`, role: "assistant", text: "Here is what the last run measured." },
    visual(`visual-${name}-1`, title, blocks),
  ], index));
  const diagrams = MERMAID.map(([kind, code], index) => session(`mermaid-${kind}`, `A ${kind} diagram`, [
    ask(`mermaid-${kind}`, `Draw the ${kind}`),
    { id: `mermaid-${kind}-reply`, role: "assistant", text: `This is how it flows.\n\n${fence(code)}\n\nEach step is drawn in the app's own look.` },
  ], SHOWN.length + index));
  const many = session("visual-many", "Several charts", [
    ask("visual-many", "Compare the runs"),
    visual("visual-many-1", "Frame time", [frames]),
    { id: "visual-many-between", role: "assistant", text: "And the bundles:" },
    visual("visual-many-2", "Bundles", [bundles]),
    visual("visual-many-3", "Suites", [suites]),
  ], SHOWN.length + MERMAID.length);
  return [...drawn, ...diagrams, many];
}
