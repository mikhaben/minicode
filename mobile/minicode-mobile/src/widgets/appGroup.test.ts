import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { ExpoConfig } from 'expo/config';
import appConfig, { APP_GROUP } from '../../app.config';
import { WIDGET_APP_GROUP } from './writer';

const root = join(__dirname, '../..');
const GROUPS = 'com.apple.security.application-groups';

function resolvedConfig(): ExpoConfig {
  const staticConfigPath = join(root, 'app.json');
  const { expo } = JSON.parse(readFileSync(staticConfigPath, 'utf8')) as { expo: ExpoConfig };
  return appConfig({ projectRoot: root, staticConfigPath, packageJsonPath: join(root, 'package.json'), config: expo });
}

describe('widget App Group', () => {
  // Defect: a target config without `entitlements` builds, but its extension reads an empty store.
  it('every extension target shares the app App Group', () => {
    const config = resolvedConfig();
    expect(config.ios?.entitlements?.[GROUPS]).toEqual([APP_GROUP]);
    const targets = readdirSync(join(root, 'targets')).filter((name) => !name.startsWith('_'));
    expect(targets.sort()).toEqual(['notifications', 'widgets']);
    for (const target of targets) {
      const makeTarget = jest.requireActual<(config: ExpoConfig) => { entitlements?: Record<string, unknown> }>(join(root, 'targets', target, 'expo-target.config.js'));
      expect({ target, groups: makeTarget(config).entitlements?.[GROUPS] }).toEqual({ target, groups: [APP_GROUP] });
    }
  });

  // Defect: the writer or the Swift readers name another group than the entitlement.
  it('the writer and the Swift readers use that group', () => {
    expect(WIDGET_APP_GROUP).toBe(APP_GROUP);
    const swift = readFileSync(join(root, 'targets/_shared/Snapshot.swift'), 'utf8');
    expect(swift).toContain(`let widgetAppGroup = "${APP_GROUP}"`);
  });
});
