import type { PairingCreated } from "@minicode/protocol";

/** A pairing code's lifetime: the daemon's `ttl_ms` (backend/server/src/auth/pairing.rs:15). */
export const PAIRING_CODE_LIFETIME_MS = 300_000;

/** When the daemon minted `code`, on the daemon's clock. */
export const mintedAt = (code: Pick<PairingCreated, "expiresAt">) => code.expiresAt - PAIRING_CODE_LIFETIME_MS;
