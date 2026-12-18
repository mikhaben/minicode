import { WORLD } from "../../world";
import { wire } from "../../wire";
import { T } from "./sessions";

const atlas = WORLD.demo.find((project) => project.id === "project-atlas")!;

const report = `# Token refresh race

The refresh path read the stored token, awaited the network, then wrote the new token back. Two
requests that both saw a 401 each started a refresh, and the slower one overwrote the newer token.

## Fix

- One refresh runs at a time; a second caller waits for the first one's result.
- A request that gets a 401 retries once with the refreshed token, then fails.

## Checked

| Case | Before | After |
| --- | --- | --- |
| Two parallel 401s | Second token lost | One refresh, both retry |
| Expired refresh token | Retry loop | Fails once, signs out |
`;

const chart = `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<title>Refresh retries</title>
<style>
  body { padding: 24px; }
  h1 { font-size: 16px; margin: 0 0 4px; }
  p { color: var(--muted); font-size: 13px; margin: 0 0 20px; }
  .bars { display: grid; gap: 10px; }
  .bar { display: grid; grid-template-columns: 7rem 1fr 3rem; align-items: center; gap: 12px; font-size: 13px; }
  .track { height: 10px; border-radius: var(--radius); background: var(--surface); border: 1px solid var(--border); overflow: hidden; }
  .fill { height: 100%; background: var(--chart-1); }
  .after .fill { background: var(--chart-2); }
  .value { color: var(--muted); text-align: right; font-variant-numeric: tabular-nums; }
</style>
</head>
<body>
<h1>Failed requests after a 401</h1>
<p>Per 1,000 expired-token requests in the refresh tests.</p>
<div class="bars">
  <div class="bar"><span>Before the fix</span><span class="track"><span class="fill" style="display:block;width:38%"></span></span><span class="value">381</span></div>
  <div class="bar after"><span>After the fix</span><span class="track"><span class="fill" style="display:block;width:1%"></span></span><span class="value">4</span></div>
</div>
</body>
</html>
`;

/** The `agents` scenario's artifacts: a report its agent Token fixer wrote and a visual the parent wrote. */
export const artifacts = [
  wire("Artifact", { id: "token-race-report", kind: "document", title: "Token refresh race", body: report, sessionId: "agent-token-fixer", sourceCwd: atlas.cwd, createdAt: T + 17000, updatedAt: T + 18000 }),
  wire("Artifact", { id: "refresh-retries-chart", kind: "html", title: "Refresh retries", body: chart, sessionId: "agent-parent", sourceCwd: atlas.cwd, createdAt: T + 25000, updatedAt: T + 25000 }),
];
