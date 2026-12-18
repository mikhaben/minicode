import { wire } from "../../wire";
import { WORLD } from "../../world";

export const notes = [wire("Note", {
  id: "note-architecture", slug: "desktop-architecture", title: "Desktop architecture",
  body: "# Desktop architecture\n\nThe daemon does the work. Clients render its protocol.\n\n- Shared state lives in packages/core.\n- Keep desktop-only adapters in the app.\n\n![architecture.png](blob:11111111-1111-4111-8111-111111111111)",
  sourceCwd: WORLD.demo[0]!.cwd,
  createdAt: 1791460800000, updatedAt: 1791464400000,
}), wire("Note", {
  id: "note-review", slug: "review-checklist", title: "Review checklist",
  body: "# Review checklist\n\nCheck the wire, meaningful tests, and the shared-package boundary.",
  createdAt: 1791457200000, updatedAt: 1791460800000,
})];
export const revision = wire("NotesRevision", { revision: 1 });
export const image = wire("NoteImage", { name: "architecture.png", ref: "blob:11111111-1111-4111-8111-111111111111" });
