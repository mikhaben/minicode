import { defineConfig } from "vitest/config";
import { DAEMON_WAIT } from "./daemon";

export default defineConfig({ test: {
  include: ["wire/wire.test.ts"], environment: "node", fileParallelism: false,
  // Eight acceptance steps, each bounded by BE support/daemon.rs DAEMON_WAIT.
  testTimeout: 8 * DAEMON_WAIT,
  // The operational cold-build deadline plus readiness and probe handshakes.
  hookTimeout: 600_000 + 2 * DAEMON_WAIT,
} });
