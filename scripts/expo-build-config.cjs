const { existsSync, readFileSync } = require("node:fs");
const { join, resolve } = require("node:path");
const { parseEnv } = require("node:util");

function readEnvFile(path) {
  try {
    return parseEnv(readFileSync(path, "utf8"));
  } catch (error) {
    if (error.code === "ENOENT") return {};
    throw error;
  }
}

function expoBuildConfig(base, projectRoot, app) {
  const root = resolve(projectRoot, "../..");
  const local = { ...readEnvFile(join(root, ".env")), ...readEnvFile(join(root, ".env.local")) };
  const get = (name) => (process.env[name] ?? local[name])?.trim() || undefined;
  const appleTeamId = get("APPLE_TEAM_ID");
  const bundleIdentifier = get(`${app}_IOS_BUNDLE_IDENTIFIER`);
  const owner = get(`${app}_EXPO_OWNER`);
  const projectId = get(`${app}_EXPO_PROJECT_ID`);
  const androidPackage = app === "MINIBOT" ? get("MINIBOT_ANDROID_PACKAGE") : undefined;
  const googleServicesFile = app === "MINIBOT" && existsSync(join(projectRoot, "google-services.json")) ? "./google-services.json" : undefined;
  return {
    ...base,
    ...(appleTeamId || bundleIdentifier ? {
      ios: { ...base.ios, ...(appleTeamId ? { appleTeamId } : {}), ...(bundleIdentifier ? { bundleIdentifier } : {}) },
    } : {}),
    ...(androidPackage || googleServicesFile ? {
      android: { ...base.android, ...(androidPackage ? { package: androidPackage } : {}), ...(googleServicesFile ? { googleServicesFile } : {}) },
    } : {}),
    ...(owner ? { owner } : {}),
    ...(projectId ? { extra: { ...base.extra, eas: { ...base.extra?.eas, projectId } } } : {}),
  };
}

module.exports = { expoBuildConfig };
