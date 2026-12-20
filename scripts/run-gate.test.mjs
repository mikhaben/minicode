import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { once } from 'node:events';
import test from 'node:test';
import { GATES, runGate, spawnStep } from './run-gate.mjs';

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

test('a signalled gate stops its running step and exits with the signal\'s code', async () => {
  const step = [process.execPath, '-e', 'process.stdout.write(`step ${process.pid}\\n`); setInterval(() => {}, 1000);'];
  const source = `import { runGate } from ${JSON.stringify(new URL('./run-gate.mjs', import.meta.url).href)};
process.exitCode = (await runGate('check', [{ name: 'step', run: ${JSON.stringify(step)} }])).code;`;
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
});
