import { describe, expect, it } from "vitest";
import type { SendingMessage } from "@minicode/protocol";
import { heldSends, hostSessionBusy, isSending, refusedSends } from "./pendingSend";

const held = (id: string, refused?: string): SendingMessage => ({
  id, method: "send", text: id, until: 1,
  ...(refused ? { refused: { code: "busy", message: refused, retryable: false, uncertain: false } } : {}),
});

// Backend D276. Defects: a refused message keeps a session reading as sending; a session the
// machine holds a message for, or one this device has just sent, reads idle in its header,
// runner or working line; a refused message is hidden from the devices that must show it.
describe("sending", () => {
  it("reads live held messages, the list row's flag and this device's own send", () => {
    expect(isSending({ sending: [held("a")] })).toBe(true);
    expect(isSending({ sending: [held("a", "no")] })).toBe(false);
    expect(isSending({ sending: true })).toBe(true);
    expect(isSending({})).toBe(false);
    expect(isSending({}, true)).toBe(true);
    expect(heldSends({ sending: [held("a"), held("b", "no")] }).map(item => item.id)).toEqual(["a"]);
    expect(refusedSends({ sending: [held("a"), held("b", "no")] }).map(item => item.id)).toEqual(["b"]);
  });

  it("counts a full session busy from the tap through its turn", () => {
    const value = (status: "idle" | "running", session: Parameters<typeof hostSessionBusy>[0]["session"]) => ({ status, session });
    expect(hostSessionBusy(value("idle", {}))).toBe(false);
    expect(hostSessionBusy(value("idle", {}), true)).toBe(true);
    expect(hostSessionBusy(value("idle", { sending: [held("a")] }))).toBe(true);
    expect(hostSessionBusy(value("idle", { sending: [held("a", "no")] }))).toBe(false);
    expect(hostSessionBusy(value("running", {}))).toBe(true);
    expect(hostSessionBusy(value("idle", { backgroundTasks: ["t"] }))).toBe(true);
  });
});
