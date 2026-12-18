// Runs the perf journeys' bench (src/app/journeys.bench.tsx) and summarizes it.
// Usage: node scripts/bench-journeys.mjs [--runs 5] [--jit] [--out file.json] [appDir ...]
// Each run is a fresh Jest process per app folder; with several folders (a baseline checkout and
// this one) the runs interleave, A then B, so both see the same machine state. `--jitless` is the
// default: Node without its JIT is the closest proxy here for Hermes, which interprets bytecode.
// Counts must agree across runs; times are reported as the median, min and max per step. Before a
// comparison, both folders need their dependencies installed.
import { spawnSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const args = process.argv.slice(2);
const option = name => { const at = args.indexOf(name); if (at < 0) return undefined; const [, value] = args.splice(at, 2); return value; };
const runs = Number(option('--runs') ?? 5);
const out = option('--out');
const jit = args.includes('--jit');
const dirs = args.filter(arg => !arg.startsWith('--')).map(dir => resolve(dir));
if (!dirs.length) dirs.push(fileURLToPath(new URL('..', import.meta.url)));

const bench = (dir, jitless) => spawnSync('pnpm', ['exec', 'jest', '--runInBand', '--testMatch', '<rootDir>/src/**/*.bench.tsx'], {
  cwd: dir, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024,
  env: { ...process.env, NODE_OPTIONS: `--no-experimental-webstorage${jitless ? ' --jitless' : ''}` },
});
// Without its JIT, Node has no WebAssembly, which Babel's Hermes parser needs: one run with it
// first fills Jest's transform cache, so the measured runs transform nothing.
if (!jit) for (const dir of dirs) {
  const warm = bench(dir, false);
  if (warm.status !== 0) { process.stderr.write(`${warm.stdout}\n${warm.stderr}\n`); throw new Error(`warm-up failed in ${dir} (exit ${warm.status})`); }
}

const results = new Map(dirs.map(dir => [dir, new Map()]));
for (let run = 0; run < runs; run++) {
  for (const dir of dirs) {
    const child = bench(dir, !jit);
    const lines = `${child.stdout}`.split('\n').filter(line => line.startsWith('BENCH '));
    if (child.status !== 0 || !lines.length) {
      process.stderr.write(`${child.stdout}\n${child.stderr}\n`);
      throw new Error(`bench failed in ${dir} (run ${run + 1}, exit ${child.status})`);
    }
    for (const line of lines) {
      const value = JSON.parse(line.slice(6));
      const list = results.get(dir).get(value.journey) ?? [];
      results.get(dir).set(value.journey, [...list, value]);
    }
    process.stderr.write(`run ${run + 1}/${runs} ${dir}\n`);
  }
}

const median = values => { const sorted = [...values].sort((a, b) => a - b); const mid = sorted.length >> 1; return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2; };
const round = value => Math.round(value * 1000) / 1000;
const summary = dirs.map(dir => ({
  dir,
  journeys: [...results.get(dir)].map(([journey, list]) => {
    const per = list.map(entry => entry.ms / entry.steps);
    const first = list[0];
    const stable = list.every(entry => entry.commits === first.commits && entry.renders === first.renders && entry.parses === first.parses);
    return {
      journey, runs: list.length, steps: first.steps,
      msPerStep: { median: round(median(per)), min: round(Math.min(...per)), max: round(Math.max(...per)) },
      commitsPerStep: round(first.commits / first.steps), rendersPerStep: round(first.renders / first.steps),
      parsesPerStep: round(first.parses / first.steps), parsedCharsPerStep: round(first.parsedChars / first.steps),
      countsStable: stable, components: first.components,
    };
  }),
}));
for (const { dir, journeys } of summary) {
  process.stdout.write(`\n${dir}\n`);
  for (const entry of journeys) {
    const shown = { ...entry };
    delete shown.components;
    process.stdout.write(`${JSON.stringify(shown)}\n`);
  }
}
if (out) writeFileSync(out, `${JSON.stringify(summary, null, 2)}\n`);
