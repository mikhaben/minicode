import { wire } from "../../wire";
import { antigravity as demoAntigravity, claude as demoClaude, codex as demoCodex, opencode as demoOpencode } from "../demo/accounts";

export const claude = wire("AccountsSnapshot", {
  ...structuredClone(demoClaude),
  manager: { status: "unmanaged" },
  accounts: [],
  places: demoClaude.places.map((place) => ({
    ...place,
    liveSessions: 0,
    login: null,
  })),
});
export const codex = wire("AccountsSnapshot", {
  ...structuredClone(demoCodex),
  manager: { status: "unmanaged" },
  accounts: [],
  places: demoCodex.places.map((place) => ({
    ...place,
    liveSessions: 0,
    login: null,
  })),
});
export const opencode = wire("AccountsSnapshot", {
  ...structuredClone(demoOpencode),
  manager: { status: "unmanaged" },
  accounts: [],
  places: demoOpencode.places.map((place) => ({ ...place, login: null })),
});
export const antigravity = wire("AccountsSnapshot", {
  ...structuredClone(demoAntigravity),
  manager: { status: "unmanaged" },
  accounts: [],
  places: demoAntigravity.places.map((place) => ({ ...place, liveSessions: 0, login: null })),
});
