import type { ConfigContext, ExpoConfig } from 'expo/config';
import { expoBuildConfig } from '../../scripts/expo-build-config.cjs';

export const APP_GROUP = 'group.com.mikeben.minicode';

const withWidgets = process.env.MINICODE_WIDGETS !== '0';

export default ({ config, projectRoot }: ConfigContext): ExpoConfig => {
  const base: ExpoConfig = expoBuildConfig(config, projectRoot, 'MINICODE');
  if (!withWidgets) return base;
  return {
    ...base,
    plugins: [...(base.plugins ?? []), '@bacons/apple-targets'],
    ios: {
      ...base.ios,
      entitlements: { ...base.ios?.entitlements, 'com.apple.security.application-groups': [APP_GROUP] },
    },
  };
};
