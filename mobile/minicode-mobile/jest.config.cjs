const { transform } = require('jest-expo/ios/jest-preset');

const SOURCE = '\\.[jt]sx?$';
const [babelJest, babelOptions] = transform[SOURCE];

module.exports = {
  preset: 'jest-expo/ios',
  testMatch: ['<rootDir>/src/**/*.test.ts', '<rootDir>/src/**/*.test.tsx'],
  setupFilesAfterEnv: ['<rootDir>/jest.setup.ts'],
  // Tests run the app as Metro builds it, through the React Compiler (app.json `experiments.reactCompiler`).
  transform: { ...transform, [SOURCE]: [babelJest, { ...babelOptions, caller: { ...babelOptions.caller, supportsReactCompiler: true } }] },
};
