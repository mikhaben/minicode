import { wire } from "../../wire";
import { WORLD } from "../../world";

export const terminals = [wire("TerminalSummary", {
  terminalId: "terminal-demo", cwd: WORLD.demo[0].cwd, shell: "/bin/zsh",
  cols: 100, rows: 24, running: true,
})];
export const banner = "Minicode mock shell\r\n\r\n\u001b[36m minicode\u001b[0m \u001b[32m❯\u001b[0m ls\r\n\u001b[34msrc/\u001b[0m  \u001b[34mpackages/\u001b[0m  README.md  package.json\r\n";
