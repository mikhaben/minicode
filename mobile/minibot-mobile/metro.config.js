const { getDefaultConfig } = require("expo/metro-config");
const { stampMetro } = require("../../scripts/app-release.cjs");
const { expo } = require("./app.json");
const config = getDefaultConfig(__dirname);
const pinned = new Set([
  "react",
  "react/jsx-runtime",
  "react/jsx-dev-runtime",
  "react-native",
]);
config.resolver.resolveRequest = (context, name, platform) =>
  pinned.has(name)
    ? {
        type: "sourceFile",
        filePath: require.resolve(name, { paths: [__dirname] }),
      }
    : context.resolveRequest(context, name, platform);
module.exports = stampMetro(config, expo.version, __dirname);
