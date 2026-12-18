import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const repository = fileURLToPath(new URL('../', import.meta.url));

function fixture(t, app) {
  const source = join(repository, 'mobile', `${app}-mobile`);
  const root = mkdtempSync(join(tmpdir(), 'expo-build-config-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const project = join(root, 'mobile', `${app}-mobile`);
  mkdirSync(project, { recursive: true });
  mkdirSync(join(root, 'scripts'));
  copyFileSync(join(repository, 'scripts/expo-build-config.cjs'), join(root, 'scripts/expo-build-config.cjs'));
  for (const name of ['app.json', 'app.config.ts', 'package.json']) copyFileSync(join(source, name), join(project, name));
  const resolve = (env = {}) => JSON.parse(execFileSync(process.execPath, [
    '--input-type=commonjs', '-e', `const { createRequire } = require('node:module');
const [source, project] = process.argv.slice(1);
const { getConfig } = createRequire(source + '/package.json')('expo/config');
process.stdout.write(JSON.stringify(getConfig(project, {
  isPublicConfig: true, skipPlugins: true, skipSDKVersionRequirement: true,
}).exp));`, source, project,
  ], {
    cwd: project, encoding: 'utf8', timeout: 10_000,
    env: { PATH: '/usr/bin:/bin', HOME: root, EXPO_NO_DOTENV: '1', ...env },
  }));
  return { root, project, resolve };
}

for (const [app, bundle] of [['minicode', 'com.mikeben.minicode'], ['minibot', 'com.mikeben.minibot']]) {
  test(`${app} public source config does not select a signing team or an Expo account`, t => {
    const { resolve } = fixture(t, app);
    const config = resolve();
    assert.equal(config.ios.bundleIdentifier, bundle);
    assert.equal(config.ios.appleTeamId, undefined);
    assert.equal(config.owner, undefined);
    assert.equal(config.extra?.eas?.projectId, undefined);
    if (app === 'minibot') {
      assert.equal(config.android.package, bundle);
      assert.equal(config.android.googleServicesFile, undefined);
    }
  });

  test(`${app} resolves local and cloud overrides without exposing signing secrets in public config`, t => {
    const { root, project, resolve } = fixture(t, app);
    const prefix = app.toUpperCase();
    const projectId = '00000000-0000-4000-8000-000000000001';
    const other = app === 'minicode' ? 'MINIBOT' : 'MINICODE';
    const syntheticSecret = 'synthetic-build-only-signing-material';
    writeFileSync(join(root, '.env'), `APPLE_TEAM_ID=TESTTEAM01\n${prefix}_EXPO_OWNER=base\n${other}_EXPO_PROJECT_ID=other-app\n`);
    writeFileSync(join(root, '.env.local'), `${prefix}_EXPO_OWNER=preview-owner\n${prefix}_EXPO_PROJECT_ID=${projectId}\n${prefix}_IOS_BUNDLE_IDENTIFIER=dev.example.local\nAPPLE_CERTIFICATE=${syntheticSecret}\n`);
    if (app === 'minibot') writeFileSync(join(project, 'google-services.json'), '{}');
    const local = resolve({ [`${prefix}_IOS_BUNDLE_IDENTIFIER`]: `dev.example.${app}`, MINIBOT_ANDROID_PACKAGE: 'dev.example.mini' });
    assert.equal(local.ios.bundleIdentifier, `dev.example.${app}`);
    assert.equal(local.ios.appleTeamId, 'TESTTEAM01');
    assert.equal(local.owner, 'preview-owner');
    assert.equal(local.extra?.eas?.projectId, projectId);
    assert.ok(!JSON.stringify(local).includes(syntheticSecret));
    if (app === 'minibot') {
      assert.equal(local.android.package, 'dev.example.mini');
      assert.equal(local.android.googleServicesFile, './google-services.json');
    }

    rmSync(join(root, '.env'));
    rmSync(join(root, '.env.local'));
    const cloud = resolve({ APPLE_TEAM_ID: 'TESTTEAM02', [`${prefix}_EXPO_OWNER`]: 'cloud-owner',
      [`${prefix}_EXPO_PROJECT_ID`]: projectId, EXPO_TOKEN: syntheticSecret });
    assert.equal(cloud.ios.appleTeamId, 'TESTTEAM02');
    assert.equal(cloud.owner, 'cloud-owner');
    assert.equal(cloud.extra?.eas?.projectId, projectId);
    assert.ok(!JSON.stringify(cloud).includes(syntheticSecret));
  });
}
