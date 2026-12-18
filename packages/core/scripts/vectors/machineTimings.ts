import { CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS } from "../../src/machineConnection";

export const MACHINE_TIMING_VECTORS: Record<string, () => string> = {
  "machine-status/timings": () =>
    `${JSON.stringify([{ input: {}, output: { connectingShownAfterMs: CONNECTING_SHOWN_AFTER_MS, connectingShownForMs: CONNECTING_SHOWN_FOR_MS } }], null, 2)}\n`,
};
