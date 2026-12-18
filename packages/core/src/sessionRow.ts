import type { AttrValue, HostSessionSummary } from "@minicode/protocol";

/** The app every Minicode and MiniBot client states in its hello and pairing body (backend D342). */
export const MINICODE_APP = "minicode";

/**
 * A session list row as the apps hold it: the daemon's summary, whether the app pinned it (the
 * `pins` topic), and the session's mascot as `sessionMascot` reads its attributes.
 */
export type SessionRow = HostSessionSummary & { pinned?: boolean; mascot?: string };

type Attributed = { attributes?: Record<string, Record<string, AttrValue>> | null };

export const BADGE_NAMESPACE = "module:plugins";
export const BADGES_SHOWN = 3;
export type SessionBadge = { key: string; text: string };
export type SessionBadges = { shown: SessionBadge[]; more: number };

export function sessionBadges(session: Attributed): SessionBadges {
  const seen = new Set<string>();
  const badges = Object.entries(session.attributes?.[BADGE_NAMESPACE] ?? {})
    .filter((entry): entry is [string, string] => typeof entry[1] === "string" && entry[1] !== "")
    .sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0)
    .filter(([, text]) => {
      if (seen.has(text)) return false;
      seen.add(text);
      return true;
    })
    .map(([key, text]) => ({ key, text }));
  return { shown: badges.slice(0, BADGES_SHOWN), more: Math.max(0, badges.length - BADGES_SHOWN) };
}

/**
 * A session's mascot: the app's own `mascot` attribute, else the one the agents module gave a
 * child (backend K7). A missing or non-string value is no mascot, which the apps show as their default.
 */
export function sessionMascot(session: Attributed): string | undefined {
  const own = session.attributes?.[`app:${MINICODE_APP}`]?.mascot;
  if (typeof own === "string") return own;
  const agents = session.attributes?.["module:agents"]?.mascot;
  return typeof agents === "string" ? agents : undefined;
}
