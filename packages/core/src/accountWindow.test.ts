import { describe, expect, it } from "vitest";
import { dayTimeText, tightestWindow } from "./accountWindow";

const MIN = 60_000;
// Monday 26 Oct 2026, 15:20 local, the mock's "now".
const now = new Date(2026, 9, 26, 15, 20).getTime();
const window = (usedPercent: number, windowMinutes: number, resetIn: number | null) =>
  ({ usedPercent, windowMinutes, resetsAt: resetIn == null ? null : now + resetIn * MIN });

describe("account window helpers", () => {
  it("uses just the time today, and names the day for a later reset or rotation", () => {
    expect(dayTimeText(new Date(2026, 9, 26, 15, 24).getTime(), now, "24h", "en-GB")).toBe("15:24");
    expect(dayTimeText(new Date(2026, 9, 27, 9).getTime(), now, "24h", "en-GB")).toBe("Tomorrow 09:00");
    expect(dayTimeText(new Date(2026, 10, 7, 9).getTime(), now, "24h", "en-GB")).toBe("7 Nov, 09:00");
  });

  it("the tightest window is the most used", () => {
    expect(tightestWindow([window(64, 10080, 5560), window(88, 300, 130), window(41, 10080, 5560)])?.usedPercent).toBe(88);
    expect(tightestWindow([])).toBeUndefined();
  });
});
