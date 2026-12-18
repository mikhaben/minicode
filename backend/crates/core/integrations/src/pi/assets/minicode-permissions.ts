import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

export function permissionDecision(mode: string | undefined, tool: string): "allow" | "ask" {
  if (["read", "grep", "find", "ls"].includes(tool)) return "allow";
  if (mode === "auto-accept-edits" && ["edit", "write"].includes(tool)) return "allow";
  // Unknown tools are not assumed read-only.
  return "ask";
}

export default function (pi: ExtensionAPI) {
  const mode = process.env.MINICODE_PI_PERMISSION_MODE;
  pi.on("tool_call", async (event, ctx) => {
    const decision = permissionDecision(mode, event.toolName);
    if (decision === "allow") return;
    if (!ctx.hasUI) return { block: true, reason: "<minicode kind=\"message\" from=\"minicode\" to=\"pi\">\nTool blocked because user confirmation is unavailable.\n</minicode>" };
    const confirmed = await ctx.ui.confirm("Allow " + event.toolName + "?", JSON.stringify(event.input, null, 2));
    if (!confirmed) return { block: true, reason: "<minicode kind=\"message\" from=\"minicode\" to=\"pi\">\nThe user declined this tool request.\n</minicode>" };
  });
}
