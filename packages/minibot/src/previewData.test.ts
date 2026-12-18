import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { PREVIEW_DATA_FILE, previewDataFile } from "../scripts/write-preview-data";
import { FIXTURE, PREVIEW_SCENARIOS } from "./fixtures";

const PATH = join(__dirname, "..", PREVIEW_DATA_FILE);
const WRITE = process.env.MINICODE_WRITE_VECTORS === "1";

describe("preview data export", () => {
  test("the populated story uses the sample identity and checkout", () => {
    expect(FIXTURE.user).toBe("Alex");
    expect(FIXTURE.copy.release.directory).toBe("~/Examples/field-notes");
    expect(FIXTURE.devices.thisName).toBe("Alex’s iPhone");
    expect(FIXTURE.alwaysAllowed[0]).toMatchObject({
      id: "field-notes",
      where: "In Field Notes",
    });
  });

  test("the checked-in JSON is createPreviewData for every preview scenario", () => {
    if (WRITE) {
      mkdirSync(dirname(PATH), { recursive: true });
      writeFileSync(PATH, previewDataFile());
    }
    expect(readFileSync(PATH, "utf8")).toBe(previewDataFile());
    expect(Object.keys(JSON.parse(readFileSync(PATH, "utf8")))).toEqual([...PREVIEW_SCENARIOS]);
  });
});
