import { PREVIEW_SCENARIOS, createPreviewData } from "../src/fixtures";

export const PREVIEW_DATA_FILE = "preview/preview-data.json";

export function previewDataFile(): string {
  const scenarios = Object.fromEntries(PREVIEW_SCENARIOS.map((scenario) => [scenario, createPreviewData(scenario)]));
  return `${JSON.stringify(scenarios, null, 2)}\n`;
}
