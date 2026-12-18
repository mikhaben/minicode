import { commandFixtures } from "../../commandFixtures";
import { wire } from "../../wire";
wire("CommandsListParams", { sessionId: "session-rich" });
export const commands = commandFixtures("stress").map((command) => wire("Command", command));
