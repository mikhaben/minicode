import type { ConfigContext, ExpoConfig } from 'expo/config';
import { expoBuildConfig } from '../../scripts/expo-build-config.cjs';

export default ({ config, projectRoot }: ConfigContext): ExpoConfig => expoBuildConfig(config, projectRoot, 'MINIBOT');
