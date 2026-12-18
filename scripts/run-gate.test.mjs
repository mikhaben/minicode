import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { once } from 'node:events';
import test from 'node:test';
import { acquireGateLock, GATE_HOLDER_ENV, GATE_LOCK_ENV, GATES, gateLockPath, runGate, spawnStep, takeoverClaim } from './run-gate.mjs';

const scripted = codes => {
  const ran = [];
  return { ran, execute: async step => { ran.push(step.name); return { code: codes[step.name] ?? 0 }; } };
};

test('an early failing step leaves the later independent steps running and the closing list names it with its exit code', async () => {
  const { ran, execute } = scripted({ lint: 2 });
  const lines = [];
  const steps = [{ name: 'catalog', run: ['a'] }, { name: 'lint', run: ['b'] }, { name: 'test', run: ['c'] }];
  const { code } = await runGate('check', steps, { execute, log: line => lines.push(line) });
  assert.deepEqual(ran, ['catalog', 'lint', 'test']);
  assert.equal(code, 1);
  const closing = lines.slice(lines.findIndex(line => line.includes('did not pass')));
  assert.deepEqual(closing, ['\ncheck gate: 1 of 3 steps did not pass:', '  failed   lint: exit 2']);
});

test('a step whose needed step failed is reported as not run, never as passed', async () => {
  const { ran, execute } = scripted({ 'cargo check': 101 });
  const lines = [];
  const steps = [
    { name: 'cargo check', run: ['a'] },
    { name: 'nextest', run: ['b'], needs: 'cargo check' },
    { name: 'icons', run: ['c'] },
  ];
  const { code, results } = await runGate('native', steps, { execute, log: line => lines.push(line) });
  assert.deepEqual(ran, ['cargo check', 'icons']);
  assert.equal(code, 1);
  assert.equal(results.get('nextest').status, 'not run');
  assert.ok(lines.includes('  not run  nextest: needs cargo check, which did not pass'));
});

test('a gate whose steps all pass exits zero and says so', async () => {
  const lines = [];
  const { code } = await runGate('check', [{ name: 'lint', run: ['a'] }], { execute: scripted({}).execute, log: line => lines.push(line) });
  assert.equal(code, 0);
  assert.equal(lines.at(-1), '\ncheck gate: all 1 steps passed');
});

test('a gate interrupted by a signal runs no further steps and lists them as not run', async () => {
  const ran = [];
  const execute = async step => { ran.push(step.name); return { code: null, signal: 'SIGTERM', interrupted: 'SIGTERM' }; };
  const lines = [];
  const { code } = await runGate('check', [{ name: 'test', run: ['a'] }, { name: 'capabilities', run: ['b'] }], { execute, log: line => lines.push(line) });
  assert.deepEqual(ran, ['test']);
  assert.equal(code, 143);
  assert.ok(lines.includes('  not run  capabilities: the gate was interrupted by SIGTERM'));
});

test('a step that needs a later or unknown step is refused before anything runs', async () => {
  const { ran, execute } = scripted({});
  await assert.rejects(runGate('native', [{ name: 'nextest', run: ['a'], needs: 'cargo check' }, { name: 'cargo check', run: ['b'] }], { execute, log: () => {} }), /needs "cargo check", which is not an earlier step/);
  assert.deepEqual(ran, []);
});

test('every needed step in both gates is an earlier step of the same gate', () => {
  for (const steps of Object.values(GATES)) {
    steps.forEach((step, index) => {
      if (step.needs) assert.ok(steps.slice(0, index).some(earlier => earlier.name === step.needs), step.name);
    });
  }
});

test('a real step reports its exit code, a signal, and a command that cannot start', async () => {
  const root = mkdtempSync(join(tmpdir(), 'run-gate-'));
  assert.deepEqual(await spawnStep({ run: [process.execPath, '-e', 'process.exit(3)'] }, root), { code: 3, signal: null, interrupted: undefined });
  assert.equal((await spawnStep({ run: [process.execPath, '-e', 'process.kill(process.pid, "SIGKILL")'] }, root)).signal, 'SIGKILL');
  assert.equal((await spawnStep({ run: ['run-gate-missing-command'] }, root)).code, 127);
});

const scratchLock = () => join(mkdtempSync(join(tmpdir(), 'run-gate-lock-')), 'gate.lock');

function startHolder(path) {
  const source = `import { acquireGateLock } from ${JSON.stringify(new URL('./run-gate.mjs', import.meta.url).href)};
const lock = await acquireGateLock('native', { path: ${JSON.stringify(path)}, worktree: '/holder/worktree', env: {}, log: () => {} });
process.stdout.write('held\\n');
process.stdin.on('end', () => { lock.release(); process.exit(0); });
process.stdin.resume();`;
  const child = spawn(process.execPath, ['--input-type=module', '-e', source], { stdio: ['pipe', 'pipe', 'inherit'] });
  const exited = once(child, 'exit');
  const held = new Promise((resolveHeld, rejectHeld) => {
    child.stdout.on('data', chunk => { if (String(chunk).includes('held')) resolveHeld(); });
    child.once('exit', code => rejectHeld(new Error(`holder exited with ${code} before taking the lock`)));
  });
  return { child, held, exited };
}

test('the gate lock is MINICODE_GATE_LOCK, else minicode-gate.lock in TMPDIR, else in /tmp, the same rule as xtask', () => {
  assert.equal(gateLockPath({}), '/tmp/minicode-gate.lock');
  assert.equal(gateLockPath({ TMPDIR: '' }), '/tmp/minicode-gate.lock');
  assert.equal(gateLockPath({ TMPDIR: '/var/folders/xy/T/' }), '/var/folders/xy/T/minicode-gate.lock');
  assert.equal(gateLockPath({ [GATE_LOCK_ENV]: '', TMPDIR: '/var/folders/xy/T/' }), '/var/folders/xy/T/minicode-gate.lock');
  assert.equal(gateLockPath({ [GATE_LOCK_ENV]: '/elsewhere/gate.lock', TMPDIR: '/var/folders/xy/T/' }), '/elsewhere/gate.lock');
});

test('a second gate waits for the running one, names it, and takes the lock once it is released', async () => {
  const path = scratchLock();
  const holder = startHolder(path);
  await holder.held;
  const lines = [];
  const log = line => {
    lines.push(line);
    if (line.includes('waiting for')) holder.child.stdin.end();
  };
  const lock = await acquireGateLock('check', { path, worktree: '/waiter/worktree', env: {}, log, pollMs: 10 });
  holder.child.stdin.end();
  await holder.exited;
  assert.equal(lines.length, 1);
  assert.match(lines[0], new RegExp(`^check gate: waiting for the native gate in /holder/worktree \\(pid ${holder.child.pid}, since \\d{4}-\\d\\d-\\d\\dT[^)]+\\) to finish`));
  assert.equal(JSON.parse(readFileSync(path, 'utf8')).pid, process.pid);
  lock.release();
  assert.equal(existsSync(path), false);
});

test('a lock whose holder is dead is taken over and the takeover is printed', async () => {
  const path = scratchLock();
  const dead = spawnSync(process.execPath, ['-e', '']).pid;
  writeFileSync(path, JSON.stringify({ gate: 'backend', worktree: '/gone/worktree', pid: dead, since: '2026-12-06T08:00:00.000Z' }));
  const lines = [];
  const lock = await acquireGateLock('native', { path, env: {}, log: line => lines.push(line), pollMs: 10 });
  assert.deepEqual(lines, [`native gate: took over the gate lock ${path} from the backend gate in /gone/worktree (pid ${dead}, since 2026-12-06T08:00:00.000Z), which is no longer running`]);
  assert.equal(JSON.parse(readFileSync(path, 'utf8')).pid, process.pid);
  lock.release();
});

test('a gate started under the gate that holds the lock runs at once and leaves the lock to its parent', async () => {
  const path = scratchLock();
  const holder = startHolder(path);
  await holder.held;
  const lines = [];
  const lock = await acquireGateLock('check', { path, env: { [GATE_HOLDER_ENV]: String(holder.child.pid) }, log: line => lines.push(line), pollMs: 10 });
  assert.equal(lock.holder, holder.child.pid);
  lock.release();
  assert.equal(JSON.parse(readFileSync(path, 'utf8')).pid, holder.child.pid);
  assert.match(lines[0], /runs under the native gate in \/holder\/worktree/);
  holder.child.stdin.end();
  await holder.exited;
  assert.equal(existsSync(path), false);
});

test('a lock file that is not a gate record fails with its path instead of being treated as free', async () => {
  const path = scratchLock();
  writeFileSync(path, 'garbage');
  await assert.rejects(acquireGateLock('check', { path, env: {}, log: () => {} }), new RegExp(`gate lock ${path} does not hold a gate record`));
});

function startTaker(path, index) {
  const source = `import { createInterface } from 'node:readline';
import { acquireGateLock } from ${JSON.stringify(new URL('./run-gate.mjs', import.meta.url).href)};
const lines = createInterface({ input: process.stdin });
const next = () => new Promise(resolveLine => lines.once('line', resolveLine));
await next();
const lock = await acquireGateLock('check', { path: ${JSON.stringify(path)}, worktree: '/taker/${index}', env: {}, log: line => process.stdout.write('log ' + line + '\\n'), pollMs: 5 });
process.stdout.write('held\\n');
await next();
lock.release();
process.stdout.write('released\\n');
process.exit(0);`;
  const child = spawn(process.execPath, ['--input-type=module', '-e', source], { stdio: ['pipe', 'pipe', 'inherit'] });
  const taker = { child, index, lines: [], exited: once(child, 'exit'), waiters: [] };
  child.once('exit', code => {
    taker.lines.push(`exit ${code}`);
    for (const waiter of taker.waiters.splice(0)) waiter();
  });
  let buffer = '';
  child.stdout.on('data', chunk => {
    buffer += chunk;
    for (let end = buffer.indexOf('\n'); end >= 0; end = buffer.indexOf('\n')) {
      taker.lines.push(buffer.slice(0, end));
      buffer = buffer.slice(end + 1);
      for (const waiter of taker.waiters.splice(0)) waiter();
    }
  });
  return taker;
}

const changed = takers => new Promise(resolveChange => { for (const taker of takers) taker.waiters.push(resolveChange); });

test('several gates taking over one dead holder at once leave exactly one holder, and the others wait for it by name', async () => {
  const path = scratchLock();
  const dead = spawnSync(process.execPath, ['-e', '']).pid;
  writeFileSync(path, JSON.stringify({ gate: 'native', worktree: '/gone/worktree', pid: dead, since: '2026-12-06T08:00:00.000Z' }));
  const takers = [0, 1, 2, 3].map(index => startTaker(path, index));
  for (const taker of takers) taker.child.stdin.write('go\n');
  const holding = () => takers.filter(taker => taker.lines.at(-1) === 'held');
  const waitingFor = (taker, holder) => taker.lines.some(line => line.startsWith(`log check gate: waiting for the check gate in /taker/${holder.index} (pid ${holder.child.pid},`));
  let remaining = [...takers];
  while (remaining.length) {
    const others = holder => remaining.filter(taker => taker !== holder);
    while (!(holding().length === 1 && others(holding()[0]).every(taker => waitingFor(taker, holding()[0])))) {
      assert.ok(holding().length <= 1, `two holders at once: ${holding().map(taker => taker.index)}`);
      for (const taker of remaining) assert.ok(!taker.lines.at(-1)?.startsWith('exit'), `taker ${taker.index} ended early: ${taker.lines.join(' | ')}`);
      await changed(remaining);
    }
    const [holder] = holding();
    assert.equal(JSON.parse(readFileSync(path, 'utf8')).pid, holder.child.pid);
    holder.child.stdin.write('release\n');
    await holder.exited;
    remaining = others(holder);
  }
  const takeovers = takers.flatMap(taker => taker.lines.filter(line => line.includes('took over')));
  assert.equal(takeovers.length, 1, takeovers.join('\n'));
  assert.equal(existsSync(path), false);
  assert.deepEqual(readdirSync(dirname(path)), []);
});

test('release removes only this process\'s own record', async () => {
  const path = scratchLock();
  const lock = await acquireGateLock('check', { path, env: {}, log: () => {} });
  const other = JSON.stringify({ gate: 'native', worktree: '/other', pid: process.pid, since: '2026-12-06T09:00:00.000Z' });
  writeFileSync(path, other);
  lock.release();
  assert.equal(readFileSync(path, 'utf8'), other);
});

const deadRecord = path => {
  const dead = spawnSync(process.execPath, ['-e', '']).pid;
  const text = JSON.stringify({ gate: 'native', worktree: '/gone/worktree', pid: dead, since: '2026-12-06T08:00:00.000Z' });
  writeFileSync(path, text);
  return { dead, text };
};

function logLines() {
  const lines = [];
  const waiters = [];
  const log = line => {
    lines.push(line);
    for (const waiter of waiters.splice(0)) waiter();
  };
  const until = async match => {
    while (!lines.some(line => match.test(line))) await new Promise(resolveLine => waiters.push(resolveLine));
    return lines.find(line => match.test(line));
  };
  return { lines, log, until };
}

test('a takeover another live gate has claimed is left to it, and the waiting gate names that gate, then names it again as the holder', async () => {
  const path = scratchLock();
  const { text } = deadRecord(path);
  const claimer = startHolder(scratchLock());
  await claimer.held;
  const claimed = JSON.stringify({ gate: 'backend', worktree: '/claimer', pid: claimer.child.pid, since: '2026-12-06T09:00:00.000Z' });
  writeFileSync(takeoverClaim(path, text), claimed);
  const { lines, log, until } = logLines();
  const acquiring = acquireGateLock('check', { path, env: {}, log, pollMs: 5 });
  try {
    await until(/taking over the gate lock/);
    assert.match(lines[0], new RegExp(`^check gate: waiting for the backend gate in /claimer \\(pid ${claimer.child.pid}, [^)]+\\), which is taking over the gate lock`));
    assert.equal(readFileSync(path, 'utf8'), text);
    writeFileSync(path, claimed);
    rmSync(takeoverClaim(path, text));
    assert.match(await until(/to finish/), new RegExp(`^check gate: waiting for the backend gate in /claimer \\(pid ${claimer.child.pid}, [^)]+\\) to finish`));
  } finally {
    claimer.child.stdin.end();
    await claimer.exited;
  }
  const lock = await acquiring;
  assert.match(lines.at(-1), /^check gate: took over the gate lock .* from the backend gate in \/claimer/);
  lock.release();
});

test('a takeover claimed by a gate that died before finishing fails with both files to delete', async () => {
  const path = scratchLock();
  const { text } = deadRecord(path);
  const gone = spawnSync(process.execPath, ['-e', '']).pid;
  writeFileSync(takeoverClaim(path, text), JSON.stringify({ gate: 'backend', worktree: '/claimer', pid: gone, since: '2026-12-06T09:00:00.000Z' }));
  await assert.rejects(acquireGateLock('check', { path, env: {}, log: () => {}, pollMs: 5 }), new RegExp(`pid ${gone} claimed the takeover .* delete ${takeoverClaim(path, text)} and ${path} once no gate is running`));
});

test('a signalled gate stops its running step and leaves the lock free before the next gate proceeds', async () => {
  const path = scratchLock();
  const step = [process.execPath, '-e', 'process.stdout.write(`step ${process.pid}\\n`); setInterval(() => {}, 1000);'];
  const source = `import { runLockedGate } from ${JSON.stringify(new URL('./run-gate.mjs', import.meta.url).href)};
process.exitCode = await runLockedGate('check', [{ name: 'step', run: ${JSON.stringify(step)} }], { path: ${JSON.stringify(path)} });`;
  const gate = spawn(process.execPath, ['--input-type=module', '-e', source], { stdio: ['ignore', 'pipe', 'inherit'] });
  const exited = once(gate, 'exit');
  let output = '';
  const stepPid = await new Promise((resolveStep, rejectStep) => {
    gate.stdout.on('data', chunk => {
      output += chunk;
      const found = output.match(/^step (\d+)$/m);
      if (found) resolveStep(Number(found[1]));
    });
    gate.once('exit', code => rejectStep(new Error(`the gate ended with ${code} before its step started: ${output}`)));
  });
  assert.equal(existsSync(path), true);
  gate.kill('SIGTERM');
  const [code] = await exited;
  let stepAlive = true;
  try {
    process.kill(stepPid, 0);
  } catch {
    stepAlive = false;
  }
  if (stepAlive) process.kill(stepPid, 'SIGKILL');
  assert.equal(stepAlive, false, 'the step outlived its gate');
  assert.equal(code, 143, output);
  assert.match(output, /not run|failed|did not pass/);
  assert.equal(existsSync(path), false);
  const lines = [];
  const next = await acquireGateLock('native', { path, env: {}, log: line => lines.push(line), pollMs: 5 });
  assert.deepEqual(lines, []);
  next.release();
});
