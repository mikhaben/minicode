import { expect, it } from "vitest";
import { composerPrimaryAction, composerStopScope } from "./index";

it.each([
  [{ undoPending: true, disabled: true, busy: true }, "undo"],
  [{ disabled: true, busy: true }, "disabled-send"],
  [{ sendDisabled: true }, "disabled-send"],
  [{ busy: true, sendDisabled: true, hasValue: true }, "stop"],
  [{ waiting: true }, "stop"],
  [{ waiting: true, hasValue: true }, "send"],
  [{ busy: true, hasValue: true, allowBusySubmit: true }, "send"],
  [{ busy: true, hasValue: true, allowBusySubmit: false }, "stop"],
  [{}, "send"],
] as const)("preserves Minicode's composer branch for %j", (input, expected) => {
  expect(composerPrimaryAction(input)).toBe(expected);
});

it("keeps foreground, missing backend, idle-none and kept-only scopes distinct", () => {
  const session = { busy: false, backend: { sessionId: "s" }, harness: "opencode", backgroundTasks: ["pnpm dev"] };
  expect(composerStopScope(session, [])).toEqual({ kind: "idle-all", work: { agents: [], commands: [], kept: ["pnpm dev"] } });
  expect(composerStopScope({ ...session, busy: true }, []).kind).toBe("foreground");
  expect(composerStopScope({ ...session, backend: undefined }, []).kind).toBe("none");
  expect(composerStopScope({ ...session, backgroundTasks: [] }, []).kind).toBe("none");
});
