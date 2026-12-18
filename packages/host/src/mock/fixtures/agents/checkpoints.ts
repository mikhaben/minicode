import { WORLD } from "../../world";
import { wire } from "../../wire";
import { files } from "../demo/files";
import { records as demoRecords } from "../demo/checkpoints";

const atlas = WORLD.demo.find((project) => project.id === "project-atlas")!;
function text(path: string): string {
  const node = files[`${atlas.cwd}/${path}`];
  if (node?.kind !== "text") throw new Error(`Expected atlas text at ${path}`);
  return node.content;
}

/** The demo's review, plus the two files "Harden token refresh" changed itself, for its overview. */
export const records = [
  ...structuredClone(demoRecords),
  { sessionId: "agent-parent", cwd: atlas.cwd, relative: "README.md", original: text("README.md").replace("\n## Development\n\nRun the checks before saving your work.\n", ""), current: text("README.md"), exact: true },
  { sessionId: "agent-parent", cwd: atlas.cwd, relative: "src/main.ts", original: text("src/main.ts").replace("Hello,", "Hi,"), current: text("src/main.ts"), exact: true },
];
/** What `checkpoints.status` reports for "Harden token refresh". */
export const review = wire("CheckpointStatus", { files: [
  { path: `${atlas.cwd}/README.md`, relative: "README.md", status: "modified", additions: 4, deletions: 0, exact: true, source: "edit", editedOutside: false, changedOutside: false, undoable: true },
  { path: `${atlas.cwd}/src/main.ts`, relative: "src/main.ts", status: "modified", additions: 1, deletions: 1, exact: true, source: "edit", editedOutside: false, changedOutside: false, undoable: true },
] });
