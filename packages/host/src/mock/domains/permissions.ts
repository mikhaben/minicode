import type { FullDiskAccess, PermissionsReport } from "@minicode/protocol";
import type { MockContext, MockDomain } from "../state";

declare module "../state" {
  interface MockSlices { permissions: { fullDiskAccess: FullDiskAccess; revision: number } }
}

function report(ctx: MockContext): PermissionsReport {
  const { homeDir, platform } = ctx.slice("backend").description;
  if (platform !== "darwin") return { platform, executable: `${homeDir}/.minicode/prod/current/linux-x64/minicode-host` };
  return {
    platform,
    executable: `${homeDir}/.minicode/prod/current/darwin-arm64/Minicode.app/Contents/MacOS/minicode-host`,
    fullDiskAccess: ctx.slice("permissions").fullDiskAccess,
    listedAs: "Minicode",
  };
}

export const permissionsDomain = {
  createSlice: () => ({ permissions: { fullDiskAccess: "off", revision: 0 } }),
  methods: {
    "backend.permissions.get": (ctx) => report(ctx),
  },
  topics: {
    "backend.permissions": (ctx, _params, sink) => {
      sink.snapshot(report(ctx), String(ctx.slice("permissions").revision));
      return { close() {} };
    },
  },
} satisfies MockDomain;
