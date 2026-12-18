const { execFileSync } = require("node:child_process");
const { writeFileSync } = require("node:fs");
const { join } = require("node:path");

/** An app build's release, in the shape a daemon's `welcome` names its own: its version, and the commit it was built from; no stamp outside a git checkout. */
function appRelease(version, cwd) {
  const git = (...args) => execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
  try {
    const [commit, committedAt] = git("log", "-1", "--format=%H %ct").split(" ");
    return { version, stamp: { committedAt: Number(committedAt), commit, dirty: git("status", "--porcelain", "--untracked-files=no") !== "" } };
  } catch {
    return { version };
  }
}

/**
 * Stamps a phone app's bundle with its release as a generated polyfill, which core's `appRelease` reads.
 * Not an EXPO_PUBLIC_ variable: Metro's transform cache kept the old value in `expo export` after it changed,
 * while a file's cache entry follows its contents.
 */
function stampMetro(config, version, dir) {
  const file = join(dir, ".app-release.js");
  writeFileSync(file, `global.__APP_RELEASE__ = ${JSON.stringify(appRelease(version, dir))};\n`);
  const polyfills = config.serializer.getPolyfills;
  config.serializer.getPolyfills = context => [...polyfills(context), file];
  return config;
}

module.exports = { appRelease, stampMetro };
