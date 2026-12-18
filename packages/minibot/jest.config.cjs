const { transform } = require("jest-expo/ios/jest-preset");
module.exports = {
  preset: "jest-expo/ios",
  moduleNameMapper: Object.fromEntries(["react", "react/jsx-runtime", "react/jsx-dev-runtime", "react-native"].map(name => ["^" + name + "$", require.resolve(name)])),
  testMatch: ["<rootDir>/src/**/*.test.ts", "<rootDir>/src/**/*.test.tsx"],
  transform: { ...transform, "^.+\\.mjs$": transform["\\.[jt]sx?$"] },
};
