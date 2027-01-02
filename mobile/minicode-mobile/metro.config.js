const { getDefaultConfig } = require("expo/metro-config");
const { stampMetro } = require("../../scripts/app-release.cjs");
const { expo } = require("./app.json");

const config = getDefaultConfig(__dirname);
config.transformer.getTransformOptions = async () => ({ transform: { experimentalImportSupport: true, inlineRequires: true } });
module.exports = stampMetro(config, expo.version, __dirname);
