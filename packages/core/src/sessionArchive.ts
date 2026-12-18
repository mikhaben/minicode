import { HostError } from "@minicode/host";

/** The extra question before a machine stops work to archive it (backend D371). */
export const STOP_AND_ARCHIVE = {
  title: "Stop and archive?",
  body: "This conversation or an agent under it is still working. It stops first, then archives.",
  yes: "Stop and archive",
} as const;

/** The machine refused an archive because something in it still works. */
export function isArchiveWorkingRefusal(error: unknown): boolean {
  return error instanceof HostError && error.wire?.reason === "session_working";
}

/** Archives; on that refusal asks, and archives again with the stop approved. `undefined` when the user declined. */
export async function archiveAskingToStop<T>(
  archive: (stopWorking: boolean) => Promise<T>,
  confirmStop: () => Promise<boolean>,
): Promise<T | undefined> {
  try {
    return await archive(false);
  } catch (error) {
    if (!isArchiveWorkingRefusal(error)) throw error;
  }
  return (await confirmStop()) ? archive(true) : undefined;
}
