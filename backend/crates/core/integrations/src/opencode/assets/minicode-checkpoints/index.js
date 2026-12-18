import { Plugin } from "@opencode/plugin";
import { connect } from "node:net";

// Holds each edit, write and patch at Minicode's checkpoint gates. A gate never fails the tool:
// any error or the 60 s timeout lets it go on.
const SOCKET = __SOCKET__;
const TOKEN = __TOKEN__;
const EDITS = ["edit", "write", "patch"];

const gate = (phase, input) =>
  new Promise((resolve) => {
    const socket = connect(SOCKET);
    socket.setTimeout(60000, () => {
      socket.destroy();
      resolve();
    });
    socket.on("connect", () => socket.write(JSON.stringify({ token: TOKEN, phase, input }) + "\n"));
    socket.once("data", () => {
      socket.end();
      resolve();
    });
    socket.once("error", () => resolve());
  });

export default Plugin.define({
  id: "minicode-checkpoints",
  setup: async (ctx) => {
    await ctx.tool.hook("execute.before", async (event) => {
      if (EDITS.includes(event.tool)) await gate("before", event);
    });
    await ctx.tool.hook("execute.after", async (event) => {
      if (EDITS.includes(event.tool)) await gate("after", event);
    });
  },
});
