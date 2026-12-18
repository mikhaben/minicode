import { commandFixtures } from "../../commandFixtures";
import { wire } from "../../wire";
wire("CommandsListParams", { sessionId: "session-rich" });
export const commands = commandFixtures("empty").map((command) => wire("Command", command));
