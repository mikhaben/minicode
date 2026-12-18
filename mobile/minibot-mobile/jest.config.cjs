const { transform } = require("jest-expo/ios/jest-preset");
const SOURCE = "\\.[jt]sx?$";
const [babelJest, babelOptions] = transform[SOURCE];
module.exports = {
  preset: "jest-expo/ios",
  testMatch: ["<rootDir>/src/**/*.test.ts", "<rootDir>/src/**/*.test.tsx"],
  setupFilesAfterEnv: ["<rootDir>/jest.setup.ts"],
  moduleNameMapper: {
    ...Object.fromEntries(
      [
        "react",
        "react/jsx-runtime",
        "react/jsx-dev-runtime",
        "react-native",
      ].map((name) => ["^" + name + "$", require.resolve(name)]),
    ),
    "^lucide-react-native$": require.resolve("lucide-react-native"),
    "^lucide-react-native/icons/(.*)$": require("path").join(require("path").dirname(require.resolve("lucide-react-native")), "icons/$1.js"),
  },
  transform: {
    ...transform,
    [SOURCE]: [
      babelJest,
      {
        ...babelOptions,
        caller: { ...babelOptions.caller, supportsReactCompiler: true },
      },
    ],
  },
};
