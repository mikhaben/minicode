import { wire } from "../../wire";
import { WORLD } from "../../world";
export { banner } from "../demo/terminals";
export const terminals = [wire("TerminalSummary", {
  terminalId: "terminal-demo", cwd: WORLD.stress[0].cwd, shell: "/bin/zsh",
  cols: 100, rows: 24, running: true,
})];
