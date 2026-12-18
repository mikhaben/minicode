import { wire } from "../../wire";
import { WORLD } from "../../world";
import { notes as demo } from "../demo/notes";
export const notes = [...demo, wire("Note", {
  id: "note-long", slug: "a-long-note-title-for-layout-review",
  title: "A long note title for layout review with project references and several implementation details",
  body: "# Review\n\nA deliberately long paragraph keeps the note editor and preview busy without changing the layout.\n\n".repeat(12),
  sourceCwd: WORLD.stress[3]!.cwd,
  createdAt: 1791464400000, updatedAt: 1791468000000,
})];
export const revision = wire("NotesRevision", { revision: 3 });
export const image = wire("NoteImage", { name: "image.png", ref: "blob:11111111-1111-4111-8111-111111111111" });
