import type { ExtensionAPI, ExtensionContext, ToolCallEvent, ToolResultEvent } from "@earendil-works/pi-coding-agent";

// Holds each edit and write at Minicode's checkpoint gates. The dialog is answered by Minicode
// and never shown; its placeholder carries the tool event.
export default function (pi: ExtensionAPI) {
  async function checkpoint(event: ToolCallEvent | ToolResultEvent, ctx: ExtensionContext) {
    if (!["edit", "write"].includes(event.toolName) || !ctx.hasUI) return;
    await ctx.ui.input("minicode.checkpoint", JSON.stringify({ phase: event.type, event }), { timeout: 60000 });
  }
  pi.on("tool_call", checkpoint);
  pi.on("tool_result", checkpoint);
}
