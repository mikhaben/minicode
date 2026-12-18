import { describe, expect, it } from "vitest";
import { createSessionSearchIndex, rankSessionSearch, searchSessionMessageMatches } from "./sessionSearch";

const search = (titles: string[], query: string, messages: readonly string[] = []) => {
  const matches = new Set(messages);
  return rankSessionSearch(titles, createSessionSearchIndex(titles, title => title), query, title => matches.has(title));
};

describe("session search ranking", () => {
  it("puts the owner's title matches ahead of times-craft and other message-only matches", () => {
    expect(search([
      "times-craft", "Improve Sessions and Add Extensions", "Investigate Account Rotation",
      "Minicode Subagent Git Requirement", "Persist Master and Captain Context",
    ], "impro", ["times-craft", "Investigate Account Rotation", "Persist Master and Captain Context"])).toEqual([
      "Improve Sessions and Add Extensions", "times-craft", "Investigate Account Rotation", "Persist Master and Captain Context",
    ]);
  });

  it("ranks exact, title prefix, word prefix, then substring", () => {
    expect(search(["Unimproved search", "Please improve search", "Improvement plan", "impro"], "impro"))
      .toEqual(["impro", "Improvement plan", "Please improve search", "Unimproved search"]);
  });

  it("requires every query word and recognizes word prefixes in any order", () => {
    expect(search(["Improve lists", "Search improvements", "Improve search", "improve unrelated"], "impro sear"))
      .toEqual(["Search improvements", "Improve search"]);
  });

  it("folds case and diacritics and collapses whitespace", () => {
    expect(search(["Un cafe", "CAFÉ résumé", "cafe\u0301   re\u0301sume\u0301"], "  CAFE\tRESUME  "))
      .toEqual(["CAFÉ résumé", "cafe\u0301   re\u0301sume\u0301"]);
  });

  it("uses punctuation as a word boundary rather than fuzzy character gaps", () => {
    expect(search(["Search/improvements", "important projects", "simpro"], "impro"))
      .toEqual(["Search/improvements", "simpro"]);
  });

  it("retains the supplied view order within each rank and does not duplicate content hits", () => {
    expect(search(["B improve", "A improve", "content-b", "content-a"], "impro", ["A improve", "content-a", "content-b"]))
      .toEqual(["B improve", "A improve", "content-b", "content-a"]);
  });

  it("returns the complete original view order for an empty query", () => {
    expect(search(["Z", "A"], " \t ", ["A"])).toEqual(["Z", "A"]);
  });

  it("never caps local title matches at the daemon's 80-hit limit", () => {
    const titles = Array.from({ length: 81 }, (_, i) => `Improve ${i}`);
    expect(search(["message", ...titles], "impro", ["message"])).toEqual([...titles, "message"]);
  });
});

describe("message word matches", () => {
  const hit = (sessionId: string, title = "Other title") => ({
    kind: "message" as const, sessionId, title, cwd: "/test", harness: "pi", updatedAt: 1, preview: "snippet",
  });

  it("requires every word across messages and title, deduplicates sessions, and retains truncation", async () => {
    const result = await searchSessionMessageMatches("improve search", async word => ({
      hits: word === "improve"
        ? [hit("both"), hit("both"), hit("partial"), hit("mixed", "SÉARCH panel")]
        : [hit("both"), hit("other-partial")],
      truncated: word === "search",
    }));
    expect(result.hits?.map(hit => hit.sessionId)).toEqual(["both", "mixed"]);
    expect(result.truncated).toBe(true);
  });

  it("searches each distinct word once and never requests an empty query", async () => {
    const calls: string[] = [];
    const call = async (word: string) => { calls.push(word); return { hits: [], truncated: false }; };
    await searchSessionMessageMatches("  Search SEARCH  improve ", call);
    expect(calls).toEqual(["SEARCH", "improve"]);
    await searchSessionMessageMatches(" \t ", call);
    expect(calls).toHaveLength(2);
  });

  it("does not turn server conversation hits into content-only matches", async () => {
    const result = await searchSessionMessageMatches("impro", async () => ({ hits: [{ ...hit("title"), kind: "conversation" }], truncated: false }));
    expect(result.hits).toEqual([]);
  });
});
