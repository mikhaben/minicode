import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { COMPANY_MARKS, MONO_PROVIDER_MARKS, PROVIDER_MARKS, companyMark, monoProviderMark } from "./providerMarks";

const desktopAsset = (path: string) => readFileSync(new URL(`../../../desktop/crates/ui/assets/${path}`, import.meta.url), "utf8");

it("provider marks are the native provider assets", () => {
  for (const [id, xml] of Object.entries(PROVIDER_MARKS))
    expect(xml).toBe(desktopAsset(`providers/${id}.svg`));
});

it("mono marks are the native composer marks drawn in currentColor, and the other marks are already mono", () => {
  for (const [id, xml] of Object.entries(MONO_PROVIDER_MARKS))
    expect(xml).toBe(desktopAsset(`icons/hugeicons/${id}-mark.svg`).replaceAll('fill="black"', 'fill="currentColor"'));
  for (const id of Object.keys(PROVIDER_MARKS)) {
    const fills = [...monoProviderMark(id)!.matchAll(/(?:fill|stop-color)="([^"]+)"/g)].map(match => match[1]);
    expect(fills.filter(fill => fill !== "none" && fill !== "currentColor")).toEqual([]);
  }
});

it("company marks are the desktop's Anthropic, OpenAI and Google marks drawn in currentColor, and each login provider names its own", () => {
  for (const [id, xml] of Object.entries(COMPANY_MARKS))
    expect(xml).toBe(desktopAsset(`icons/hugeicons/${id}-mark.svg`).replaceAll('fill="black"', 'fill="currentColor"'));
  expect(companyMark("claude")).toBe(COMPANY_MARKS.anthropic);
  expect(companyMark("codex")).toBe(COMPANY_MARKS.openai);
  expect(companyMark("antigravity")).toBe(COMPANY_MARKS.google);
  expect(companyMark("opencode")).toBeUndefined();
});
