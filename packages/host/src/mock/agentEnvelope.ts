import type { AgentMessage } from "@minicode/protocol";

export function envelope(messages: readonly AgentMessage[]): string {
  return messages.map((message) => {
    const attributes = ([["kind", message.kind], ["status", message.status], ["from", message.from], ["to", message.to], ["generation", message.generation?.toString()], ["requestId", message.requestId], ["deliveryId", message.deliveryId]] as const)
      .filter(([, value]) => value).map(([name, value]) => `${name}="${value}"`).join(" ");
    return `<minicode ${attributes}>\n${message.body}\n</minicode>`;
  }).join("\n\n");
}
