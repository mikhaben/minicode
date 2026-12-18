import { spawn } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { expect, it } from "vitest";
import { killGroup } from "./daemon.ts";

const EXITED_UNREAPED_GROUP = '$| = 1; my $p = fork; if (!$p) { setpgrp(0, 0); exit 0 } select(undef, undef, undef, 0.2); print "$p\\n"; sleep 30';

it("stopping a group whose members all exited but are not yet reaped does not throw", async () => {
  const parent = spawn("/usr/bin/perl", ["-e", EXITED_UNREAPED_GROUP], { stdio: ["ignore", "pipe", "inherit"] });
  try {
    const [line] = await once(createInterface({ input: parent.stdout! }), "line");
    const pid = Number(line);
    if (process.platform === "darwin") expect(() => process.kill(-pid, 0)).toThrow(expect.objectContaining({ code: "EPERM" }));
    const signalled: NodeJS.Signals[] = [];
    const leader = { pid, exitCode: null, signalCode: null, kill: (signal: NodeJS.Signals) => { signalled.push(signal); return true; } } as unknown as ChildProcess;
    expect(() => killGroup(leader, "SIGKILL")).not.toThrow();
    expect(signalled).toEqual(["SIGKILL"]);
  } finally {
    parent.kill("SIGKILL");
  }
});

it("stopping a running group signals it", async () => {
  const child = spawn("/bin/sleep", ["30"], { detached: true, stdio: "ignore" });
  const exited = once(child, "exit");
  killGroup(child, "SIGTERM");
  const [code, signal] = await exited;
  expect({ code, signal }).toEqual({ code: null, signal: "SIGTERM" });
});
