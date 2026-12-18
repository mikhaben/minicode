import { expect, test } from "vitest";
import { automationComposerText, automationMentionText, automationOutgoingText, automationSpans } from "./automationMentions";

const mention = (id: string, name: string) => ({ id, name });

test("an editable field shows the name and sends the one picked", () => {
  const picks = [mention("a1", "Release"), mention("a2", "Release")];
  const sent = `${automationMentionText(picks[1]!)} vs ${automationMentionText(picks[0]!)}`;
  const shown = automationComposerText(sent);
  expect(shown).toEqual({ text: "@@Release vs @@Release", automations: [picks[1], picks[0]] });
  expect(automationOutgoingText(shown.text, shown.automations)).toBe(sent);
});

test("an edited name is no longer a mention", () => {
  const picks = [mention("a1", "Nightly triage")];
  expect(automationSpans("see @@Nightly triage now", picks)).toEqual([{ start: 4, end: 20, pick: 0 }]);
  expect(automationSpans("see @@Nightly tri now", picks)).toEqual([]);
  expect(automationSpans("see @@Nightly triages", picks)).toEqual([]);
  expect(automationSpans("mail@@Nightly triage", picks)).toEqual([]);
  expect(automationOutgoingText("see @@Nightly tri", picks)).toBe("see @@Nightly tri");
});

test("the longest picked name wins and offsets count UTF-16 units", () => {
  const picks = [mention("a", "Daily"), mention("b", "Daily run")];
  expect(automationSpans("😀 @@Daily run", picks)).toEqual([{ start: 3, end: 14, pick: 1 }]);
});

test("plain text passes through unchanged", () => {
  expect(automationComposerText("Ask @@Nightly triage")).toEqual({ text: "Ask @@Nightly triage", automations: [] });
  expect(automationOutgoingText("Ask @@Nightly triage", [])).toBe("Ask @@Nightly triage");
});
