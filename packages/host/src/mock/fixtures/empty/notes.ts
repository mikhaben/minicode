import { wire } from "../../wire";
export const notes = [];
export const revision = wire("NotesRevision", { revision: 0 });
export const image = wire("NoteImage", { name: "image.png", ref: "blob:11111111-1111-4111-8111-111111111111" });
