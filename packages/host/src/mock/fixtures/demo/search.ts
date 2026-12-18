import { wire } from "../../wire";
export const pending = wire("SearchState", { status: "pending", matches: [], truncated: false });
