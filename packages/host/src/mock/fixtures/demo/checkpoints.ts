import { wire } from "../../wire";
import { WORLD } from "../../world";
import { files } from "./files";
const cwd = WORLD.demo[0].cwd;
const node = files[`${cwd}/src/main.ts`];
if (node.kind !== "text") throw new Error("Expected demo source text");
const readme = files[`${cwd}/README.md`];
if (readme.kind !== "text") throw new Error("Expected demo README text");
// Two session edits with an outside save between them: the review keeps both runs.
const firstEdit = readme.content.replace("Run the checks before saving your work.", "Run checks.");
const outsideSave = firstEdit.replace("Run checks.", "Run the tests.");
export const records: { sessionId: string; cwd: string; relative: string; original: string; current: string; exact: boolean; segments?: [string, string][] }[] = [
  { sessionId: "session-rich", cwd, relative: "README.md", original: firstEdit.replace("## Development", "## Setup"), current: readme.content, exact: false, segments: [[firstEdit.replace("## Development", "## Setup"), firstEdit], [outsideSave, readme.content]] },
  { sessionId: "session-rich", cwd, relative: "src/main.ts", original: node.content.replace("Hello,", "Hi,"), current: node.content, exact: true },
];
export const review = wire("CheckpointStatus", { files: [
  { path: `${cwd}/README.md`, relative: "README.md", status: "modified", additions: 2, deletions: 2, exact: false, source: "edit", editedOutside: true, changedOutside: false, undoable: false, undoBlock: "edited_outside" },
  { path: `${cwd}/src/main.ts`, relative: "src/main.ts", status: "modified", additions: 1, deletions: 1, exact: true, source: "edit", editedOutside: false, changedOutside: false, undoable: true },
] });
