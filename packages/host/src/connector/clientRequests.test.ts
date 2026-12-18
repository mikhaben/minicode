import { describe, expect, it } from "vitest";
import { setup, flush } from "./socket.testHelpers";
import type { FakeSocket } from "./socket.testHelpers";

const clientSub = (socket: FakeSocket) => socket.frames().filter(frame => frame.t === "sub" && frame.topic === "client.requests").at(-1)!;
const request = (id = "preflight") => ({ requestId: id, kind: "editorPreflight", params: { paths: ["/test"] }, expiresAt: Date.now() + 5000 });
const respond = (socket: FakeSocket) => socket.frames().filter(frame => frame.t === "req" && frame.method === "client.respond").at(-1)!;

describe("connector client requests", () => {
  it("subscribes on each welcome and responds through the connection that received the request", async () => {
    const { connector, clock, open } = setup(); const socket = await open();
    const contexts: unknown[] = []; connector.onClientRequest("editorPreflight", async (params, context) => { contexts.push([params, context]); return { blockers: [] }; });
    const data = request(); socket.frame({ t: "snap", id: clientSub(socket).id, cursor: "a", data: { requests: [data] } });
    expect(contexts).toEqual([]); clock.advance(); await flush();
    expect(contexts).toEqual([[{ paths: ["/test"] }, { requestId: "preflight", expiresAt: data.expiresAt, refused: undefined, origin: { environmentId: "local", name: "local" } }]]);
    const response = respond(socket); expect(response.params).toEqual({ requestId: "preflight", result: { blockers: [] } });
    socket.frame({ t: "res", id: response.id, ok: {} }); await flush();
    socket.drop(); clock.advance(250); const replacement = await open(); expect(clientSub(replacement).id).not.toBe(clientSub(socket).id); connector.close();
  });
  it("re-asks a refused answer with the wire refusal in context", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const refused: unknown[] = [];
    connector.onClientRequest("editorPreflight", async (_, context) => { refused.push(context.refused); return { blockers: [] }; });
    socket.frame({ t: "snap", id: clientSub(socket).id, cursor: "a", data: { requests: [request()] } }); clock.advance(); await flush();
    const failure = { code: "bad_request", reason: "invalid_result", message: "invalid blockers", retryable: false, uncertain: false };
    socket.frame({ t: "res", id: respond(socket).id, err: failure }); await flush(); clock.advance(); await flush();
    expect(refused).toEqual([undefined, failure]);
    expect(socket.frames().filter(frame => frame.method === "client.respond")).toHaveLength(2);
    socket.frame({ t: "res", id: respond(socket).id, ok: {} }); await flush(); connector.close();
  });
  it("does not call a handler for requests withdrawn before the scheduled delivery", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); let called = false;
    connector.onClientRequest("editorPreflight", async () => { called = true; return { blockers: [] }; });
    socket.frame({ t: "snap", id: clientSub(socket).id, cursor: "a", data: { requests: [request()] } });
    socket.frame({ t: "evt", id: clientSub(socket).id, cursor: "b", data: { requests: [] } }); clock.advance(); await flush();
    expect(called).toBe(false); expect(respond(socket)).toBeUndefined(); connector.close();
  });
  it("delivers a pending request to a handler registered late", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); let count = 0;
    socket.frame({ t: "snap", id: clientSub(socket).id, cursor: "a", data: { requests: [request()] } }); clock.advance(); await flush();
    expect(respond(socket)).toBeUndefined();
    connector.onClientRequest("editorPreflight", async () => { count++; return { blockers: [] }; }); clock.advance(); await flush();
    expect(count).toBe(1); expect(respond(socket).params).toMatchObject({ requestId: "preflight" });
    socket.frame({ t: "res", id: respond(socket).id, ok: {} }); await flush(); connector.close();
  });
  it("drops an answer still being composed when its connection is replaced", async () => {
    const { connector, clock, open } = setup(); const socket = await open();
    let resolve!: (value: { blockers: [] }) => void;
    connector.onClientRequest("editorPreflight", () => new Promise(yes => { resolve = yes; }));
    socket.frame({ t: "snap", id: clientSub(socket).id, cursor: "a", data: { requests: [request()] } }); clock.advance(); await flush();
    socket.drop(); clock.advance(250); const replacement = await open(); resolve({ blockers: [] }); await flush();
    expect(respond(socket)).toBeUndefined(); expect(respond(replacement)).toBeUndefined(); connector.close();
  });
  it("forwards handler errors and does not answer requests already expired", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); let calls = 0;
    connector.onClientRequest("editorPreflight", async () => { calls++; throw new Error("Cannot inspect editors"); });
    socket.frame({ t: "snap", id: clientSub(socket).id, cursor: "a", data: { requests: [{ ...request(), expiresAt: 0 }, request("current")] } }); clock.advance(); await flush();
    expect(calls).toBe(1); expect(respond(socket).params).toMatchObject({ requestId: "current", error: { code: "internal", message: "Cannot inspect editors" } });
    socket.frame({ t: "res", id: respond(socket).id, ok: {} }); await flush(); connector.close();
  });
});
