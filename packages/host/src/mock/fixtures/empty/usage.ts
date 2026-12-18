import { wire } from "../../wire";
export const unavailable = wire("UsageResult", {
  kind: "fetch",
  usage: { windows: [], resets: [], failure: { reason: "notSignedIn", message: "Not signed in" } },
});
export const pi = wire("UsageResult", {
  kind: "fetch",
  usage: { windows: [], resets: [], failure: { reason: "notSignedIn", message: "Pi has no saved OAuth login" } },
});
