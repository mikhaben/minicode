import type { FullDiskAccess, PermissionsReport } from "@minicode/protocol";

/**
 * System Settings' Full Disk Access pane, by the anchors macOS registers for it
 * (`com.apple.preference.security`, `Privacy_AllFiles`). `capabilities/default.json` allows the
 * opener exactly this URL.
 */
export const FULL_DISK_ACCESS_URL = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

export function fullDiskAccessBadge(value: FullDiskAccess | null | undefined): { label: string; tone: "ok" | "neutral" } {
  if (value === "on") return { label: "On", tone: "ok" };
  if (value === "off") return { label: "Off", tone: "neutral" };
  return { label: "Unknown", tone: "neutral" };
}

/**
 * The app bundle around the daemon's executable, which is what Full Disk Access lists; a daemon
 * that runs a bare executable is listed by that path.
 */
export function grantedPath(executable: string): string {
  const at = executable.lastIndexOf(".app/Contents/MacOS/");
  return at < 0 ? executable : executable.slice(0, at + ".app".length);
}

export function fullDiskAccessHolder(report: Pick<PermissionsReport, "executable" | "listedAs">): string {
  const path = grantedPath(report.executable);
  return report.listedAs ?? path.split("/").pop() ?? path;
}
