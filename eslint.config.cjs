const { createRequire } = require('node:module');
const { resolve } = require('node:path');
const mobileRequire = createRequire(resolve(__dirname, 'mobile/minicode-mobile/package.json'));
const expo = mobileRequire('eslint-config-expo/flat');
const parser = expo.find(config => config.languageOptions?.parser)?.languageOptions.parser;
if (!parser) throw new Error('Expo must supply its existing TypeScript ESLint parser');

module.exports = [
  { ignores: ['**/node_modules/**', '**/target/**', '**/vendor/**', '**/dist/**', 'mobile/*/ios/**', 'mobile/*/android/**', '**/.expo/**', 'desktop/parity/corpus/**', 'docs/plans/refs/**', 'packages/protocol/src/generated.ts'] },
  { files: ['**/*.{ts,tsx,mts,cts}'], languageOptions: { parser } },
  ...require('./scripts/eslint-standards.cjs')(),
];
