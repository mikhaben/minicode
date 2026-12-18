import type { SessionSearchHit, SessionSearchResult } from "@minicode/protocol";
import { createSessionSearchIndex, normalizeSessionSearch, rankSessionSearch, searchSessionMessageMatches } from "../../src/sessionSearch";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const NORMALIZE = ["", "  Plan  the\ttrip  ", "Café Crème", "ÅNGSTRÖM", "naïve résumé", "Straße", "ΣΟΦΟΣ", "é", "Zoë’s list", " wide　space "];

type Row = { id: string; title: string };
const ROWS: Row[] = [
  { id: "a", title: "Trip notes" },
  { id: "b", title: "trip" },
  { id: "c", title: "Plan the trip" },
  { id: "d", title: "Roadtrip budget" },
  { id: "e", title: "Café plans" },
  { id: "f", title: "Weekly sync" },
  { id: "g", title: "snake_case helper" },
  { id: "h", title: "" },
  { id: "i", title: "Ready to get going" },
];
const RANK: { query: string; messages: string[] }[] = [
  { query: "", messages: [] },
  { query: "trip", messages: [] },
  { query: "TRIP", messages: ["f"] },
  { query: "plan trip", messages: [] },
  { query: "cafe", messages: [] },
  { query: "ip no", messages: [] },
  { query: "snake_c", messages: [] },
  { query: "case", messages: [] },
  { query: "budget", messages: ["a", "d", "h"] },
  { query: "get", messages: [] },
  { query: "zzz", messages: ["h", "b"] },
];

const hit = (sessionId: string, kind: SessionSearchHit["kind"], title: string, blockId?: string): SessionSearchHit => ({
  kind, sessionId, title, cwd: "/tmp/p", harness: "claude", updatedAt: 1, preview: blockId ? `found in ${blockId}` : "", ...(blockId ? { blockId, role: "user" } : {}),
});
const MESSAGES: { query: string; results: [string, SessionSearchResult][] }[] = [
  { query: "   ", results: [] },
  { query: "hotel", results: [["hotel", { hits: [hit("s1", "message", "Trip", "b1"), hit("s2", "conversation", "Hotel")] }]] },
  {
    query: "hotel paris",
    results: [
      ["hotel", { hits: [hit("s1", "message", "Trip", "b1"), hit("s2", "message", "Paris weekend", "b2"), hit("s3", "message", "Other", "b3")] }],
      ["paris", { hits: [hit("s1", "message", "Trip", "b9"), hit("s4", "message", "Paris", "b4")], truncated: true }],
    ],
  },
  { query: "Café cafe", results: [["cafe", { hits: [hit("s5", "message", "Notes", "b5")] }]] },
  { query: "a b", results: [["a", { hits: [hit("s6", "message", "x", "b6")] }], ["b", { hits: [hit("s6", "message", "x", "b7")] }]] },
];

export const SESSION_SEARCH_VECTORS: Record<string, () => string | Promise<string>> = {
  "session-search/normalize": () => vectorFile(NORMALIZE.map((text) => ({ input: { text }, output: normalizeSessionSearch(text) }))),
  "session-search/rank": () =>
    vectorFile(RANK.map((input) => {
      const index = createSessionSearchIndex(ROWS, (row) => row.title);
      const ranked = rankSessionSearch(ROWS, index, input.query, (row) => input.messages.includes(row.id));
      return { input: { rows: ROWS, ...input }, output: ranked.map((row) => row.id) };
    })),
  "session-search/message-matches": async () =>
    vectorFile(await Promise.all(MESSAGES.map(async (input) => {
      const results = new Map(input.results);
      const asked: string[] = [];
      const output = await searchSessionMessageMatches(input.query, async (word) => {
        asked.push(word);
        return results.get(word) ?? { hits: [] };
      });
      return { input, output: { asked, hits: output.hits?.map((found) => [found.sessionId, found.blockId ?? null]) ?? [], truncated: !!output.truncated } };
    }))),
};
