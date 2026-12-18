import { describe, expect, it, vi } from "vitest";
import { reminderPresets, reminderTime } from "./reminders";

describe("reminder presets", () => {
  it("describes the five ordered choices on the selected clock without changing the captured date", () => {
    const Formatter = Intl.DateTimeFormat;
    const locale = vi.spyOn(Intl, "DateTimeFormat").mockImplementation((_locale, options) => new Formatter("en-US", options));
    try {
      const now = new Date(2026, 8, 13, 17, 30);
      const captured = now.getTime();
      const presets = reminderPresets(now, "24h");
      expect(presets).toEqual([
        { id: "reminder:1h", label: "In 1 hour (18:30)", dueAt: new Date(2026, 8, 13, 18, 30).getTime() },
        { id: "reminder:3h", label: "In 3 hours (20:30)", dueAt: new Date(2026, 8, 13, 20, 30).getTime() },
        { id: "reminder:evening", label: "This evening (18:00)", dueAt: new Date(2026, 8, 13, 18).getTime() },
        { id: "reminder:tomorrow", label: "Tomorrow (09:00)", dueAt: new Date(2026, 8, 14, 9).getTime() },
        { id: "reminder:next-week", label: "Next week (Mon 09:00)", dueAt: new Date(2026, 8, 14, 9).getTime() },
      ]);
      expect(reminderPresets(now, "12h").map((preset) => preset.label.replace(/\s/g, " "))).toEqual([
        "In 1 hour (6:30 PM)", "In 3 hours (8:30 PM)", "This evening (6:00 PM)", "Tomorrow (9:00 AM)", "Next week (Mon 9:00 AM)",
      ]);
      expect(now.getTime()).toBe(captured);
    } finally { locale.mockRestore(); }
  });

  it.each([18, 19])("keeps the evening description but disables its deadline at %i:00", (hour) => {
    const presets = reminderPresets(new Date(2026, 8, 14, hour), "24h");
    expect(presets.find((preset) => preset.id === "reminder:evening")?.dueAt).toBeNull();
    expect(presets.find((preset) => preset.id === "reminder:next-week")?.dueAt).toBe(new Date(2026, 8, 21, 9).getTime());
  });

  it("uses elapsed hours across midnight", () => {
    const now = new Date(2026, 8, 11, 23, 45);
    expect(reminderTime("reminder:1h", now)).toBe(
      new Date(2026, 8, 12, 0, 45).getTime(),
    );
    expect(reminderTime("reminder:3h", now)).toBe(now.getTime() + 10_800_000);
  });

  it("never schedules this evening in the past", () => {
    expect(
      reminderTime("reminder:evening", new Date(2026, 8, 11, 17, 59)),
    ).toBe(new Date(2026, 8, 11, 18).getTime());
    expect(
      reminderTime("reminder:evening", new Date(2026, 8, 11, 18)),
    ).toBeNull();
    expect(
      reminderTime("reminder:evening", new Date(2026, 8, 11, 23)),
    ).toBeNull();
  });

  it("uses local 9am tomorrow across a year boundary", () => {
    expect(reminderTime("reminder:tomorrow", new Date(2026, 11, 31, 21))).toBe(
      new Date(2027, 0, 1, 9).getTime(),
    );
  });

  it.each([
    [11, 14], // Friday -> Monday
    [13, 14], // Sunday -> Monday
    [14, 21], // Monday -> next Monday, even before 9am
  ])("chooses next Monday from September %i", (day, monday) => {
    expect(reminderTime("reminder:next-week", new Date(2026, 8, day, 8))).toBe(
      new Date(2026, 8, monday, 9).getTime(),
    );
  });

  it("rejects unknown and cancel actions", () => {
    expect(reminderTime("reminder:cancel")).toBeNull();
    expect(reminderTime("unknown")).toBeNull();
  });
});
