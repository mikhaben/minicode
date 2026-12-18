import { HostError } from "@minicode/host";
import { describe, expect, it, vi } from "vitest";

import { archiveAskingToStop } from "./sessionArchive";

const refused = (reason: string) => new HostError("refused", { wire: { code: "conflict", reason, message: "refused", retryable: false, uncertain: false } });

describe("archiveAskingToStop", () => {
  // Defects: it asks without a refusal, retries without approval, approves on a decline, or turns
  // another refusal into the stop question.
  it("asks only on the working refusal and sends the approval only after a yes", async () => {
    const archive = vi.fn(async (stopWorking: boolean) => stopWorking);
    const ask = vi.fn(async () => true);
    await expect(archiveAskingToStop(archive, ask)).resolves.toBe(false);
    expect(ask).not.toHaveBeenCalled();

    archive.mockRejectedValueOnce(refused("session_working"));
    await expect(archiveAskingToStop(archive, ask)).resolves.toBe(true);
    expect(archive).toHaveBeenLastCalledWith(true);

    archive.mockClear();
    archive.mockRejectedValueOnce(refused("session_working"));
    await expect(archiveAskingToStop(archive, async () => false)).resolves.toBeUndefined();
    expect(archive).toHaveBeenCalledOnce();

    ask.mockClear();
    archive.mockRejectedValueOnce(refused("user_message_held"));
    await expect(archiveAskingToStop(archive, ask)).rejects.toMatchObject({ wire: { reason: "user_message_held" } });
    expect(ask).not.toHaveBeenCalled();
  });
});
