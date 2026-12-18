const { defineConfig } = require('eslint/config');
const expoConfig = require('eslint-config-expo/flat');

module.exports = defineConfig([
  expoConfig,
  { ignores: ['dist/**', 'ios/**', '.expo/**'] },
  { files: ['**/*.{ts,tsx}'], rules: { '@typescript-eslint/no-require-imports': 'error', 'react-hooks/exhaustive-deps': 'error' } },
  ...require('../../scripts/eslint-standards.cjs')('mobile/minicode-mobile/'),
]);
