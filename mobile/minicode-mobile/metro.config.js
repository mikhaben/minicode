const { getDefaultConfig } = require("expo/metro-config");
const { stampMetro } = require("../../scripts/app-release.cjs");
const { expo } = require("./app.json");
module.exports = stampMetro(getDefaultConfig(__dirname), expo.version, __dirname);
