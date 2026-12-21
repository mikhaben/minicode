import { spawn } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { linkSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { constants } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';

const repository = resolve(dirname(fileURLToPath(import.meta.url)), '..');

export const GATES = {
  check: [
    { name: 'catalog', run: ['pnpm', 'check:catalog'] },
    { name: 'unused exports', run: ['node', 'scripts/check-unused-exports.mjs'] },
    { name: 'lint', run: ['pnpm', 'lint'] },
    { name: 'feed website marks', run: ['node', 'scripts/generate-feed-website-marks.mjs', '--check'] },
    { name: 'minicode phone lint', run: ['pnpm', '--filter', '@minicode/minicode-mobile', 'lint'] },
    { name: 'minibot phone lint', run: ['pnpm', '--filter', '@minicode/minibot-mobile', 'lint'] },
    { name: 'check script tests', run: ['node', '--test', 'scripts/*.test.mjs'] },
    { name: 'monorepo layout', run: ['node', 'scripts/check-monorepo-layout.mjs'] },
    { name: 'package boundaries', run: ['node', 'scripts/check-package-boundaries.mjs'] },
    { name: 'theme literals', run: ['node', 'scripts/check-theme-literals.mjs'] },
    { name: 'doc links', run: ['node', 'scripts/check-doc-links.mjs'] },
    { name: 'typecheck', run: ['pnpm', 'typecheck'] },
    { name: 'test', run: ['pnpm', 'test'] },
    { name: 'process tests', run: ['pnpm', 'test:process'] },
    { name: 'capabilities', run: ['pnpm', 'check:capabilities'] },
    { name: 'modal entries', run: ['pnpm', '--filter', '@minicode/modals', 'exec', 'node', 'scripts/check-entries.mjs'] },
  ],
  native: [
    { name: 'rust code standards', run: ['node', 'scripts/check-code-standards.mjs', '--rust'] },
    { name: 'cargo fmt', run: ['cargo', 'fmt', '--check'], cwd: 'desktop' },
    { name: 'cargo check', run: ['cargo', 'check', '--locked', '--workspace', '--bins'], cwd: 'desktop' },
    { name: 'clippy', run: ['cargo', 'clippy', '--locked', '--all-targets', '--', '-D', 'warnings'], cwd: 'desktop', needs: 'cargo check' },
    { name: 'nextest', run: ['cargo', 'nextest', 'run', '--workspace', '--locked'], cwd: 'desktop', needs: 'cargo check' },
    { name: 'doctests', run: ['cargo', 'test', '--workspace', '--locked', '--doc'], cwd: 'desktop', needs: 'cargo check' },
    { name: 'native source', run: ['node', 'scripts/check-native-source.mjs'] },
    { name: 'vendor', run: ['node', 'desktop/scripts/check-vendor.mjs'] },
    { name: 'child processes', run: ['node', 'desktop/scripts/check-child-processes.mjs'] },
    { name: 'icons', run: ['node', 'desktop/scripts/export-icons.mjs', '--check'] },
    { name: 'wire daemon driver', run: ['node', '--test', 'scripts/wire-daemon.test.mts'], cwd: 'desktop' },
  ],
  backend: [
    { name: 'xtask check', run: ['cargo', 'xtask', 'check'], cwd: 'backend' },
  ],
};

const FORWARDED = ['SIGINT', 'SIGTERM', 'SIGHUP'];

export const GATE_LOCK_ENV = 'MINICODE_GATE_LOCK';
export const GATE_HOLDER_ENV = 'MINICODE_GATE_LOCK_HOLDER';
const LOCK_POLL_MS = 1_000;

export function gateLockPath(env = process.env) {
  return env[GATE_LOCK_ENV] || join(env.TMPDIR || '/tmp', 'minicode-gate.lock');
}

function processAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === 'EPERM';
  }
}

function readLock(path) {
  let text;
  try {
    text = readFileSync(path, 'utf8');
  } catch (error) {
    if (error.code === 'ENOENT') return undefined;
    throw error;
  }
  try {
    const holder = JSON.parse(text);
    if (Number.isInteger(holder.pid)) return { text, holder };
  } catch {}
  throw new Error(`gate lock ${path} does not hold a gate record (${JSON.stringify(text.slice(0, 200))}); delete it once no gate is running`);
}

const holderText = holder => `the ${holder.gate} gate in ${holder.worktree} (pid ${holder.pid}, since ${holder.since})`;

function staged(path, text) {
  const file = `${path}.${process.pid}.${randomUUID()}`;
  writeFileSync(file, text);
  return file;
}

function linkExclusive(path, text) {
  const file = staged(path, text);
  try {
    linkSync(file, path);
    return true;
  } catch (error) {
    if (error.code === 'EEXIST') return false;
    throw error;
  } finally {
    rmSync(file, { force: true });
  }
}

export function takeoverClaim(path, deadText) {
  return `${path}.takeover-${createHash('sha256').update(deadText).digest('hex').slice(0, 16)}`;
}

function takeOver(path, dead, record) {
  const claim = takeoverClaim(path, dead.text);
  if (!linkExclusive(claim, record)) {
    const claimer = readLock(claim);
    if (claimer && !processAlive(claimer.holder.pid) && readLock(path)?.text === dead.text) {
      throw new Error(`gate lock ${path}: pid ${claimer.holder.pid} claimed the takeover from ${holderText(dead.holder)} and is gone before finishing; delete ${claim} and ${path} once no gate is running`);
    }
    return { claimer };
  }
  try {
    if (readLock(path)?.text !== dead.text) return {};
    renameSync(staged(path, record), path);
    return { taken: true };
  } finally {
    rmSync(claim, { force: true });
  }
}

export async function acquireGateLock(gate, { path = gateLockPath(), worktree = repository, env = process.env, log = console.log, pollMs = LOCK_POLL_MS } = {}) {
  const record = JSON.stringify({ gate, worktree, pid: process.pid, since: new Date().toISOString() });
  const held = () => ({ holder: process.pid, release: () => { if (readLock(path)?.text === record) rmSync(path, { force: true }); } });
  let reportedHolder;
  let reportedClaim;
  for (;;) {
    if (linkExclusive(path, record)) return held();
    const current = readLock(path);
    if (!current) continue;
    const { holder } = current;
    if (String(holder.pid) === env[GATE_HOLDER_ENV]) {
      log(`${gate} gate: runs under ${holderText(holder)}, which holds the gate lock ${path}`);
      return { holder: holder.pid, release: () => {} };
    }
    if (!processAlive(holder.pid)) {
      const { taken, claimer } = takeOver(path, current, record);
      if (taken) {
        log(`${gate} gate: took over the gate lock ${path} from ${holderText(holder)}, which is no longer running`);
        return held();
      }
      if (claimer && claimer.text !== reportedClaim) {
        log(`${gate} gate: waiting for ${holderText(claimer.holder)}, which is taking over the gate lock ${path} from ${holderText(holder)}`);
        reportedClaim = claimer.text;
      }
    } else if (current.text !== reportedHolder) {
      log(`${gate} gate: waiting for ${holderText(holder)} to finish; gates share one machine and take the lock ${path} in turn`);
      reportedHolder = current.text;
    }
    await sleep(pollMs);
  }
}

export function spawnStep(step, root = repository) {
  return new Promise(resolveStep => {
    const child = spawn(step.run[0], step.run.slice(1), { cwd: join(root, step.cwd ?? '.'), stdio: 'inherit' });
    let interrupted;
    const forward = signal => {
      interrupted = signal;
      child.kill(signal);
    };
    for (const signal of FORWARDED) process.on(signal, forward);
    const settle = outcome => {
      for (const signal of FORWARDED) process.off(signal, forward);
      resolveStep({ ...outcome, interrupted });
    };
    child.on('error', error => settle({ code: 127, error: error.message }));
    child.on('exit', (code, signal) => settle({ code, signal }));
  });
}

function describe(outcome) {
  if (outcome.error) return `could not start: ${outcome.error}`;
  if (outcome.signal) return `killed by ${outcome.signal}`;
  return `exit ${outcome.code}`;
}

export async function runGate(gate, steps, { execute = spawnStep, log = console.log } = {}) {
  const results = new Map();
  let interrupted;
  for (const step of steps) {
    if (step.needs && !results.has(step.needs)) throw new Error(`${gate} gate: step "${step.name}" needs "${step.needs}", which is not an earlier step of this gate; list the needed step before it`);
    if (interrupted) {
      results.set(step.name, { status: 'not run', reason: `the gate was interrupted by ${interrupted}` });
      continue;
    }
    if (step.needs && results.get(step.needs).status !== 'passed') {
      results.set(step.name, { status: 'not run', reason: `needs ${step.needs}, which did not pass` });
      log(`\n${gate} gate: ${step.name}: not run; needs ${step.needs}, which did not pass`);
      continue;
    }
    log(`\n${gate} gate: ${step.name}: ${step.run.join(' ')}${step.cwd ? ` (in ${step.cwd})` : ''}`);
    const outcome = await execute(step);
    const passed = outcome.code === 0 && !outcome.signal && !outcome.error;
    results.set(step.name, { status: passed ? 'passed' : 'failed', reason: describe(outcome) });
    interrupted = outcome.interrupted;
  }
  const unpassed = [...results].filter(([, result]) => result.status !== 'passed');
  if (!unpassed.length) {
    log(`\n${gate} gate: all ${steps.length} steps passed`);
    return { code: 0, results };
  }
  log(`\n${gate} gate: ${unpassed.length} of ${steps.length} steps did not pass:`);
  for (const [name, result] of unpassed) log(`  ${result.status === 'failed' ? 'failed ' : 'not run'}  ${name}: ${result.reason}`);
  return { code: interrupted ? 128 + constants.signals[interrupted] : 1, results };
}

export async function runLockedGate(gate, steps, { path = gateLockPath() } = {}) {
  const lock = await acquireGateLock(gate, { path });
  process.on('exit', lock.release);
  process.env[GATE_HOLDER_ENV] = String(lock.holder);
  const { code } = await runGate(gate, steps);
  return code;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const gate = process.argv[2];
  if (!GATES[gate]) {
    console.error(`run-gate: unknown gate "${gate}"; name one of ${Object.keys(GATES).join(', ')}`);
    process.exit(2);
  }
  process.exitCode = await runLockedGate(gate, GATES[gate]);
}
