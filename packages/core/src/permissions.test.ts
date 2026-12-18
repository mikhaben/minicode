import { expect, it } from "vitest";
import { fullDiskAccessHolder, grantedPath } from "./permissions";

// Defect: the executable inside the bundle shown where System Settings lists the app, so the owner looks for a path it never shows.
it("names the app bundle a daemon runs from, else the bare executable", () => {
  expect(grantedPath("/Users/demo/.minicode/prod/current/darwin-arm64/Minicode.app/Contents/MacOS/minicode-host")).toBe(
    "/Users/demo/.minicode/prod/current/darwin-arm64/Minicode.app",
  );
  expect(grantedPath("/Users/demo/.minicode/prod/bin/minicode-host")).toBe("/Users/demo/.minicode/prod/bin/minicode-host");
});

// Defect: a fixed brand named in place of the helper the daemon reports, so the owner looks for an entry System Settings never lists.
it("names the holder the daemon reports, else its granted path's file name", () => {
  expect(fullDiskAccessHolder({ executable: "/Synthetic/Minicode.app/Contents/MacOS/minicode-host", listedAs: "Minicode Host" })).toBe("Minicode Host");
  expect(fullDiskAccessHolder({ executable: "/Synthetic/Minicode.app/Contents/MacOS/minicode-host", listedAs: null })).toBe("Minicode.app");
  expect(fullDiskAccessHolder({ executable: "/Synthetic/bin/minicode-host" })).toBe("minicode-host");
});
