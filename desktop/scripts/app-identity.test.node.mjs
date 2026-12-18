import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { checkAppIdentity } from './app-identity.mjs';
const client = 'com.mikeben.minibot.desktop', helper = 'com.minicode.desktop';
const clauses = ' and anchor apple generic and certificate leaf[subject.OU] = "SYNTHETIC-TEAM"';
async function fixture(t, appRequirement, daemonRequirement) {
  const root = await mkdtemp(join(tmpdir(), 'desktop-identity-')); t.after(() => rm(root, { recursive: true, force: true }));
  const app = join(root, 'Mini.app'), payload = join(app, 'Contents/Resources/host-payload/darwin-arm64'); await mkdir(payload, { recursive: true });
  for (const name of ['minicode-host', 'Info.plist', 'CodeResources']) await writeFile(join(payload, name), 'Synthetic unchanged ' + name);
  const run = args => ({ status: 0, stdout: args[0] === '--verify' ? '' : 'designated => ' + (args.at(-1) === app ? appRequirement : daemonRequirement), stderr: '' });
  return { app, payload, run };
}
test('MiniBot changes only its exact client identifier, preserving every helper certificate clause and byte', async t => {
  const f = await fixture(t, `identifier "${client}"${clauses}`, `identifier "${helper}"${clauses}`);
  await checkAppIdentity(f.app, { clientIdentifier: client, requireSigned: true, run: f.run });
  for (const name of ['minicode-host', 'Info.plist', 'CodeResources']) assert.equal(await readFile(join(f.payload, name), 'utf8'), 'Synthetic unchanged ' + name);
});
for (const [name, appRequirement, daemonRequirement] of [
  ['wrong client', `identifier "${helper}"${clauses}`, `identifier "${helper}"${clauses}`],
  ['different certificate', `identifier "${client}"${clauses}`, `identifier "${helper}"${clauses.replace('SYNTHETIC-TEAM', 'OTHER-TEAM')}`],
  ['missing signing clauses', `identifier "${client}" and `, `identifier "${helper}" and `],
  ['unclosed certificate value', `identifier "${client}" and certificate leaf[subject.OU] = "BROKEN`, `identifier "${helper}" and certificate leaf[subject.OU] = "BROKEN`],
  ['extra identifier', `identifier "${client}"${clauses} and identifier "${client}"`, `identifier "${helper}"${clauses} and identifier "${client}"`],
  ['signed client, ad-hoc helper', `identifier "${client}"${clauses}`, 'cdhash H"synthetic"'],
]) test(`MiniBot refuses ${name}`, async t => {
  const f = await fixture(t, appRequirement, daemonRequirement);
  await assert.rejects(checkAppIdentity(f.app, { clientIdentifier: client, run: f.run }));
});
test('both ad-hoc identities warn honestly and requireSigned refuses them', async t => {
  const f = await fixture(t, 'cdhash H"app"', 'cdhash H"helper"');
  assert.equal(await checkAppIdentity(f.app, { clientIdentifier: client, run: f.run }), "Signed ad hoc: macOS will ask for this app's permissions again after each rebuild.");
  await assert.rejects(checkAppIdentity(f.app, { clientIdentifier: client, run: f.run, requireSigned: true }), /Signed ad hoc/);
});
