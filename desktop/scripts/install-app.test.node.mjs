import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { requireCommittedPayload } from './install.mjs';

const commit = 'b1778662969f8582c3c3c7593316fb60a337ca89';
async function payload(t, stamp) {
  const root = await mkdtemp(join(tmpdir(), 'install-app-payload-')); t.after(() => rm(root, { recursive: true, force: true }));
  const path = join(root, 'version.json');
  await writeFile(path, JSON.stringify({ version: '0.2.0-dev', buildId: 'fixture-build', protocol: 2, ...(stamp ? { stamp } : {}) }));
  return path;
}

test('a payload built from uncommitted backend changes is refused, naming the backend and its commit', async t => {
  const path = await payload(t, { committedAt: 1793279159, commit, dirty: true });
  await assert.rejects(requireCommittedPayload(path, '/synthetic/backend'), /uncommitted changes in \/synthetic\/backend on top of b1778662\. Commit or stash them/);
});
test('a payload without a build stamp is refused, since no other build orders against it', async t => {
  const path = await payload(t, null);
  await assert.rejects(requireCommittedPayload(path, '/synthetic/backend'), /has no build stamp/);
});
test('a local payload without a build stamp is installable rather than blocked as unordered', async t => {
  const path = await payload(t, null);
  await requireCommittedPayload(path, '/synthetic/backend', { allowUnstamped: true });
});
test('a payload stamped with a committed backend installs', async t => {
  const path = await payload(t, { committedAt: 1793279159, commit, dirty: false });
  await requireCommittedPayload(path, '/synthetic/backend');
});
