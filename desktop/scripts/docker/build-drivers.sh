#!/usr/bin/env bash
set -euo pipefail

out=/runtime/bin
mkdir -p "$out"
cd /work/desktop
cargo test --locked --no-run --message-format json \
    -p minicode-native --test linux_ime --test linux_notify \
    -p minicode-connection --test linux_keyring > /tmp/drivers.json
node --input-type=module -e '
import { copyFileSync, readFileSync } from "node:fs";
const wanted = new Set(["linux_ime", "linux_notify", "linux_keyring"]);
const built = new Map();
for (const line of readFileSync("/tmp/drivers.json", "utf8").split("\n")) {
  if (!line.startsWith("{")) continue;
  const message = JSON.parse(line);
  if (message.reason === "compiler-artifact" && message.executable && wanted.has(message.target.name)) built.set(message.target.name, message.executable);
}
const missing = [...wanted].filter(name => !built.has(name));
if (missing.length) throw new Error(`cargo built no executable for ${missing.join(", ")}`);
for (const [name, executable] of built) copyFileSync(executable, `${process.argv[1]}/${name}`);
console.log(`build-drivers: ${[...built.keys()].sort().join(", ")} copied to ${process.argv[1]}`);
' "$out"
