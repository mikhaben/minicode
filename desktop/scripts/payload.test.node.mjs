import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { chmod, cp, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { execFileSync } from 'node:child_process';
import { buildPayload } from './build-payload.mjs';
import { validatePackagedPayload } from './payload.mjs';
import * as payloadApi from './payload.mjs';

const sha = text => createHash('sha256').update(text).digest('hex');

test('a local payload build without a GitHub origin reaches cargo rather than failing repository discovery', async t => {
  const root = await mkdtemp(join(tmpdir(), 'payload-no-origin-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync('git', ['-C', root, 'init', '-q'], { timeout: 10_000 });
  const previous = process.env.MINICODE_RELEASE_REPO;
  delete process.env.MINICODE_RELEASE_REPO;
  try {
    for (const origin of [undefined, 'https://example.invalid/mirror/repo.git']) {
      if (origin) execFileSync('git', ['-C', root, 'remote', 'add', 'origin', origin], { timeout: 10_000 });
      const calls = [];
      assert.equal(await buildPayload({ backend: root, output: root, targetDir: join(root, 'target'), target: 'darwin-arm64', run: async (args, options) => {
        calls.push(args);
        assert.equal(options.releaseRepo, undefined);
        await writeFile(join(root, 'manifest.json'), JSON.stringify({ files: { 'darwin-arm64/minicode-host': {} } }));
        return 0;
      } }), 0);
      assert.deepEqual(calls, [['--target', 'darwin-arm64'], ['--check', '--target', 'darwin-arm64']]);
      assert.throws(() => payloadApi.releaseRepository(root), /origin/);
    }
  } finally {
    if (previous === undefined) delete process.env.MINICODE_RELEASE_REPO;
    else process.env.MINICODE_RELEASE_REPO = previous;
  }
});

test('a payload asked for every available target builds and checks the Linux ones beside the required one', async t => {
  const root = await mkdtemp(join(tmpdir(), 'payload-available-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, 'linux-x64'));
  await writeFile(join(root, 'manifest.json'), JSON.stringify({ files: { 'darwin-arm64/minicode-host': {}, 'linux-x64/minicode-host': {} } }));
  const calls = [];
  assert.equal(await buildPayload({ backend: root, output: root, targetDir: join(root, 'target'), target: 'darwin-arm64', allAvailable: true, run: async args => { calls.push(args); return 0; } }), 0);
  assert.deepEqual(calls, [['--target', 'darwin-arm64', '--all-available'], ['--check', '--target', 'darwin-arm64', '--all-available']]);
});

test('a payload without a GitHub origin leaves the release repository unset in cargo', async t => {
  const root = await mkdtemp(join(tmpdir(), 'payload-unset-repo-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync('git', ['-C', root, 'init', '-q'], { timeout: 10_000 });
  await mkdir(join(root, 'bin'));
  await writeFile(join(root, 'manifest.json'), JSON.stringify({ files: { 'darwin-arm64/minicode-host': {} } }));
  const log = join(root, 'environment');
  await writeFile(join(root, 'bin/cargo'), `#!/bin/sh\nprintf '%s\\n' "\${MINICODE_RELEASE_REPO+set}" >> '${log}'\n`);
  await chmod(join(root, 'bin/cargo'), 0o755);
  const previousPath = process.env.PATH;
  const previousRepo = process.env.MINICODE_RELEASE_REPO;
  try {
    process.env.PATH = `${join(root, 'bin')}:${previousPath}`;
    delete process.env.MINICODE_RELEASE_REPO;
    assert.equal(await buildPayload({ backend: root, output: root, targetDir: join(root, 'target'), target: 'darwin-arm64' }), 0);
    assert.equal(await readFile(log, 'utf8'), '\n\n');
  } finally {
    process.env.PATH = previousPath;
    if (previousRepo === undefined) delete process.env.MINICODE_RELEASE_REPO;
    else process.env.MINICODE_RELEASE_REPO = previousRepo;
  }
});

async function payload(t, target, { hostMode = 0o700 } = {}) {
  const dir = await mkdtemp(join(tmpdir(), 'packaged-payload-')); t.after(() => rm(dir, { recursive: true, force: true }));
  await mkdir(join(dir, target));
  const files = target.startsWith('darwin-')
    ? [['minicode-host', 0o700], ['Info.plist', 0o600], ['CodeResources', 0o600]]
    : [['minicode-host', 0o700]];
  const manifest = { version: 1, files: {} };
  for (const [file, mode] of files) {
    const text = `synthetic ${file}`;
    await writeFile(join(dir, target, file), text);
    await chmod(join(dir, target, file), file === 'minicode-host' ? hostMode : mode);
    manifest.files[`${target}/${file}`] = { sha256: sha(text), size: text.length, mode };
  }
  const bytes = JSON.stringify(manifest);
  await writeFile(join(dir, 'manifest.json'), bytes);
  await writeFile(join(dir, 'version.json'), JSON.stringify({ buildId: sha(bytes), version: '0.1.0', protocol: 1 }));
  return dir;
}

const signed = calls => args => { calls.push(args); return { status: 0, stdout: '', stderr: 'designated => identifier "com.minicode.desktop"' }; };

test('an unchanged macOS payload passes and its flat helper files are verified as one signed helper', async t => {
  const dir = await payload(t, 'darwin-arm64');
  const calls = [];
  assert.equal(await validatePackagedPayload(dir, { platform: 'darwin', run: signed(calls) }).then(id => id.length), 64);
  assert.deepEqual(calls.map(args => args[0]), ['--verify', '-d']);
});

test('a macOS helper whose signature no longer verifies is refused', async t => {
  const dir = await payload(t, 'darwin-arm64');
  const broken = () => ({ status: 1, stdout: '', stderr: 'code object is not signed at all' });
  await assert.rejects(validatePackagedPayload(dir, { platform: 'darwin', run: broken }), /validly signed/);
});

test('a changed file, a changed manifest or a changed mode is refused', async t => {
  const run = signed([]);
  const edited = await payload(t, 'darwin-arm64');
  await writeFile(join(edited, 'darwin-arm64/Info.plist'), 'synthetic Info.plisX');
  await assert.rejects(validatePackagedPayload(edited, { platform: 'darwin', run }), /SHA-256/);
  const manifest = await payload(t, 'darwin-arm64');
  await writeFile(join(manifest, 'manifest.json'), '{"version":1,"files":{}}');
  await assert.rejects(validatePackagedPayload(manifest, { platform: 'darwin', run }), /SHA-256/);
  const mode = await payload(t, 'darwin-arm64');
  await chmod(join(mode, 'darwin-arm64/minicode-host'), 0o755);
  await assert.rejects(validatePackagedPayload(mode, { platform: 'darwin', run }), /expected mode 0700, actual 0755/);
});

test('an installed Linux host must be 0755 so a non-root user can run a root-installed package, while its manifest keeps 0700', async t => {
  const installed = await payload(t, 'linux-x64', { hostMode: 0o755 });
  assert.ok(await validatePackagedPayload(installed, { platform: 'linux' }));
  const private_ = await payload(t, 'linux-x64');
  await assert.rejects(validatePackagedPayload(private_, { platform: 'linux' }), /expected mode 0755, actual 0700/);
});

test('selected payloads preserve the all-target metadata and require every selected file', async t => {
  const dir = await payload(t, 'darwin-arm64');
  const manifest = JSON.parse(await readFile(join(dir, 'manifest.json')));
  manifest.files['linux-x64/minicode-host'] = { sha256: sha('linux'), size: 5, mode: 0o700 };
  const bytes = JSON.stringify(manifest);
  await writeFile(join(dir, 'manifest.json'), bytes);
  await writeFile(join(dir, 'version.json'), JSON.stringify({ buildId: sha(bytes) }));
  const options = { target: 'darwin-arm64', platform: 'darwin', run: signed([]) };
  assert.equal(await validatePackagedPayload(dir, options), sha(bytes));
  await assert.rejects(validatePackagedPayload(dir, { ...options, target: 'linux-x64' }), /linux-x64/);
  await mkdir(join(dir, 'linux-x64'));
  await writeFile(join(dir, 'linux-x64/minicode-host'), 'WRONG');
  await assert.rejects(validatePackagedPayload(dir, options), /SHA-256/);
  await rm(join(dir, 'linux-x64'), { recursive: true });
  await rm(join(dir, 'darwin-arm64/Info.plist'));
  await assert.rejects(validatePackagedPayload(dir, options), /Info.plist/);
});

test('an internally valid replacement with the same backend stamp is not the supplied artifact', async t => {
  const input = await payload(t, 'linux-x64', { hostMode: 0o755 });
  const output = await mkdtemp(join(tmpdir(), 'payload-copy-'));
  t.after(() => rm(output, { recursive: true, force: true }));
  await cp(input, output, { recursive: true });
  const options = { target: 'linux-x64', platform: 'linux' };
  await payloadApi.assertPayloadMatches(input, output, options);
  const manifest = JSON.parse(await readFile(join(output, 'manifest.json')));
  const replacement = 'another valid daemon';
  await writeFile(join(output, 'linux-x64/minicode-host'), replacement);
  manifest.files['linux-x64/minicode-host'] = { sha256: sha(replacement), size: replacement.length, mode: 0o700 };
  const bytes = JSON.stringify(manifest);
  await writeFile(join(output, 'manifest.json'), bytes);
  await writeFile(join(output, 'version.json'), JSON.stringify({ buildId: sha(bytes), version: '0.1.0', protocol: 1 }));
  await validatePackagedPayload(output, options);
  await assert.rejects(payloadApi.assertPayloadMatches(input, output, options), /manifest.json.*expected.*actual/);
});

test('a selected target cannot omit a required file from its otherwise valid manifest', async t => {
  const dir = await payload(t, 'darwin-arm64');
  const manifest = JSON.parse(await readFile(join(dir, 'manifest.json')));
  delete manifest.files['darwin-arm64/Info.plist'];
  const bytes = JSON.stringify(manifest);
  await writeFile(join(dir, 'manifest.json'), bytes);
  await writeFile(join(dir, 'version.json'), JSON.stringify({ buildId: sha(bytes) }));
  await assert.rejects(validatePackagedPayload(dir, { target: 'darwin-arm64', platform: 'darwin', run: signed([]) }), /Info.plist/);
});
