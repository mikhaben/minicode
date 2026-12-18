import { describe, expect, it, vi } from "vitest";
import type { ClientRequests, SkillList } from "@minicode/protocol";
import { createRouter } from "./index";
import { createManualScheduler, createMockHost } from "../mock";
import type { ScenarioName } from "../mock";
import { setup as connectorSetup, flush, welcome } from "../connector/socket.testHelpers";
import type { FakeSocket } from "../connector/socket.testHelpers";
import type { HostDataSource } from "../types";

function hosts(primaryScenario: ScenarioName = "demo", peerScenario: ScenarioName = "empty") {
  const scheduler = createManualScheduler();
  const primary = createMockHost({ scenario: primaryScenario, scheduler, environmentId: "home" });
  const peer = createMockHost({ scenario: peerScenario, scheduler, environmentId: "peer" });
  const router = createRouter({ primary }); router.addPeer("peer", peer);
  scheduler.advance(0);
  return { primary, peer, router, scheduler };
}

describe("router dispatch", () => {
  it("forwards peer subscription end errors and suppresses later delivery", async () => {
    const { router, peer } = hosts();
    let captured!: import("../types").SubscriptionHandlers<"skills">;
    vi.spyOn(peer, "subscribe").mockImplementation(((_topic, _params, handlers) => {
      captured = handlers as typeof captured;
      return { close() {}, restart() {}, input() {} };
    }) as typeof peer.subscribe);
    const seen = vi.fn(), end = vi.fn();
    router.subscribe("skills", {}, { snapshot() {}, event() {}, error: seen, end }, { env: "peer" });
    const wire = { code: "limit_exceeded" as const, message: "subscriber_bytes=100, asked for 101", limit: { name: "subscriber_bytes", max: 100, actual: 101 } };
    captured.error?.(wire); captured.end?.("overflow", "last");
    captured.error?.(wire);
    await flush();
    expect(seen).toHaveBeenCalledExactlyOnceWith(wire);
    expect(end).toHaveBeenCalledExactlyOnceWith("overflow", "last");
  });
  it("unknown_env_offline", async () => {
    const { router, primary, peer } = hosts();
    const homeCall = vi.spyOn(primary, "call"), peerCall = vi.spyOn(peer, "call");
    const homeSubscribe = vi.spyOn(primary, "subscribe"), peerSubscribe = vi.spyOn(peer, "subscribe");
    await expect(router.call("projects.list", {}, { env: "missing" })).rejects.toMatchObject({ wire: { code: "unavailable", reason: "environment_offline" } });
    const ended = vi.fn(), snapshot = vi.fn();
    const sub = router.subscribe("skills", {}, { snapshot, event() {}, end: ended }, { env: "missing" });
    expect(ended).not.toHaveBeenCalled(); sub.restart(); sub.input(new Uint8Array([1]), { seq: 1 }); await flush();
    expect(ended).toHaveBeenCalledExactlyOnceWith("environment_offline", undefined); expect(snapshot).not.toHaveBeenCalled();
    expect(homeCall).not.toHaveBeenCalled(); expect(peerCall).not.toHaveBeenCalled();
    expect(homeSubscribe).not.toHaveBeenCalled(); expect(peerSubscribe).not.toHaveBeenCalled(); sub.close();
  });
  it("dispatches home, peer and unknown environments without removing env or options", async () => {
    const { router, peer } = hosts();
    const options = { env: "peer", signal: new AbortController().signal, commandId: "retained" };
    const call = vi.spyOn(peer, "call");
    expect(await router.call("backend.describe", {})).toMatchObject({ environmentId: "home" });
    expect(await router.call("backend.describe", {}, { env: "home" })).toMatchObject({ environmentId: "home" });
    expect(await router.call("backend.describe", {}, options)).toMatchObject({ environmentId: "peer" });
    expect(call).toHaveBeenCalledWith("backend.describe", {}, options);
    await expect(router.call("projects.list", {}, { env: "unknown" })).rejects.toMatchObject({ wire: { reason: "environment_offline" } });
    await expect(router.call("projects.list", {}, { env: "" })).rejects.toMatchObject({ wire: { reason: "environment_offline" } });
    expect(await router.call("files.readText", { path: "/Users/demo/code/minicode/README.md" }, { env: "home" })).toMatchObject({ content: expect.stringContaining("minicode") });
  });
  it("routes subscriptions by environment as well as calls", () => {
    const { router, scheduler } = hosts(); const homeRows: SkillList[] = [], peerRows: SkillList[] = [];
    const homeSub = router.subscribe("skills", {}, { snapshot: rows => homeRows.push(rows), event() {} });
    const peerSub = router.subscribe("skills", {}, { snapshot: rows => peerRows.push(rows), event() {} }, { env: "peer" });
    scheduler.advance(0);
    expect(homeRows[0].skills.length).toBeGreaterThan(0); expect(peerRows).toEqual([{ skills: [], truncated: false }]);
    homeSub.close(); peerSub.close();
  });
  it("forwards an env from the primary's machines and refuses one that was disconnected", async () => {
    const { router, scheduler } = hosts("demo", "empty");
    const rows = await router.call("projects.list", {}, { env: "mock-remote" });
    expect(rows.map(row => row.id)).toEqual(["project-remote-gateway"]);
    const sshRows: SkillList[] = [];
    const sub = router.subscribe("skills", {}, { snapshot: rows => sshRows.push(rows), event() {} }, { env: "mock-remote" });
    scheduler.advance(0); expect(sshRows[0].skills.length).toBeGreaterThan(0); expect(sshRows[0].skills.every(skill => skill.path.startsWith("/home/demo/"))).toBe(true); sub.close();
    await router.call("machines.disconnect", { id: "machine-gateway" }); scheduler.advance(0);
    await expect(router.call("projects.list", {}, { env: "mock-remote" })).rejects.toMatchObject({ wire: { reason: "environment_offline" } });
  });
  // Defect: a peer's own SSH machines stay reachable through the peer, so a paired device drives machines it never paired with (root D03).
  it("a peer's SSH machine is not routable", async () => {
    const scheduler = createManualScheduler();
    const primary = createMockHost({ scenario: "empty", scheduler, environmentId: "home" });
    const peer = createMockHost({ scenario: "demo", scheduler, environmentId: "peer" });
    const peerSubscribe = vi.spyOn(peer, "subscribe"), peerCall = vi.spyOn(peer, "call");
    const router = createRouter({ primary }); router.addPeer("peer", peer); scheduler.advance(0);
    expect(await peer.call("projects.list", {}, { env: "mock-remote" })).toHaveLength(1); peerCall.mockClear();
    await expect(router.call("projects.list", {}, { env: "mock-remote" })).rejects.toMatchObject({ wire: { reason: "environment_offline" } });
    const end = vi.fn(); router.subscribe("skills", {}, { snapshot() {}, event() {}, end }, { env: "mock-remote" }); await flush();
    expect(end).toHaveBeenCalledExactlyOnceWith("environment_offline", undefined);
    expect(peerCall).not.toHaveBeenCalled();
    expect(peerSubscribe.mock.calls.map(([topic]) => topic)).not.toContain("machines");
  });
  it("prefers a direct peer to an SSH route to the same daemon, including when offline", async () => {
    const { router, scheduler } = hosts();
    const direct = createMockHost({ scenario: "empty", scheduler, environmentId: "mock-remote" });
    router.addPeer("mock-remote", direct); scheduler.advance(0);
    expect(await router.call("projects.list", {}, { env: "mock-remote" })).toEqual([]);
    direct.simulateReconnect();
    await expect(router.call("projects.list", {}, { env: "mock-remote" })).rejects.toMatchObject({ wire: { reason: "environment_offline" } });
    router.removePeer("mock-remote");
    expect((await router.call("projects.list", {}, { env: "mock-remote" }))[0].id).toBe("project-remote-gateway");
  });
  it("fails offline peers immediately, ends active subscriptions once and permits a fresh subscription after reopening", async () => {
    const { router, peer, scheduler } = hosts();
    const end = vi.fn(), snapshot = vi.fn();
    router.subscribe("skills", {}, { snapshot, event() {}, end }, { env: "peer" }); scheduler.advance(0);
    peer.simulateReconnect();
    await expect(router.call("projects.list", {}, { env: "peer" })).rejects.toMatchObject({ name: "HostError", wire: { code: "unavailable", reason: "environment_offline" } });
    await flush(); expect(end.mock.calls).toEqual([["environment_offline", undefined]]);
    const offlineEnd = vi.fn(); const offline = router.subscribe("skills", {}, { snapshot() {}, event() {}, end: offlineEnd }, { env: "peer" });
    offline.restart(); await flush(); expect(offlineEnd).toHaveBeenCalledWith("environment_offline", undefined);
    scheduler.advance(0); await flush(); expect(end).toHaveBeenCalledOnce(); expect(snapshot).toHaveBeenCalledOnce();
    const fresh = vi.fn(); router.subscribe("skills", {}, { snapshot: fresh, event() {} }, { env: "peer" }); scheduler.advance(0);
    expect(fresh).toHaveBeenCalledWith({ skills: [], truncated: false }, expect.any(String), undefined);
  });
  it("retains the primary connector's wait and reports only its status", async () => {
    const { connector, open } = connectorSetup(); const router = createRouter({ primary: connector });
    const result = router.call("projects.list", {}); const statuses = vi.fn(); router.onStatus(statuses);
    expect(router.status.kind).toBe("connecting");
    const socket = await open(); const req = socket.frames().find(frame => frame.t === "req")!;
    socket.frame({ t: "res", id: req.id, ok: [] }); await expect(result).resolves.toEqual([]);
    expect(router.status).toBe(connector.status); expect(statuses).toHaveBeenCalledWith(connector.status); connector.close();
  });
});

describe("router shared state", () => {
  // Defect: retry resends whichever machine lists the id first, so an equal id on another machine is sent twice and the named one never.
  it("retry targets the named machine", async () => {
    const { router, primary, peer } = hosts("stress", "stress");
    expect(primary.outbox).toHaveLength(1); expect(peer.outbox).toHaveLength(1);
    await router.retry("uncertain-demo", "peer");
    expect(peer.outbox).toEqual([]); expect(primary.outbox).toMatchObject([{ commandId: "uncertain-demo" }]);
  });
  it("concatenates outboxes, retries the named source and publishes membership and outbox changes", async () => {
    const { router, primary, peer, scheduler } = hosts("stress", "stress");
    const changes = vi.fn(); const stop = router.onOutbox(changes);
    expect(router.outbox).toHaveLength(2);
    peer.simulateReconnect();
    await expect(router.retry("uncertain-demo", "peer")).rejects.toMatchObject({ wire: { reason: "environment_offline" } });
    await router.retry("uncertain-demo"); expect(primary.outbox).toEqual([]); expect(peer.outbox).toHaveLength(1);
    scheduler.advance(0); await router.retry("uncertain-demo", "peer"); expect(router.outbox).toEqual([]);
    await expect(router.retry("missing")).rejects.toMatchObject({ wire: { code: "not_found" } });
    await expect(router.retry("missing", "unknown")).rejects.toMatchObject({ wire: { reason: "environment_offline" } });
    expect(changes).toHaveBeenLastCalledWith([]);
    const added = createMockHost({ scenario: "stress", scheduler, environmentId: "added" });
    router.addPeer("added", added); expect(changes.mock.calls.at(-1)![0]).toHaveLength(1);
    router.removePeer("added"); expect(changes).toHaveBeenLastCalledWith([]); stop();
  });
  it("adds, replaces and removes peers without retaining subscriptions or status listeners", async () => {
    const { router, peer, scheduler } = hosts(); const changes = vi.fn(), end = vi.fn(); const stop = router.onPeers(changes);
    router.subscribe("skills", {}, { snapshot() {}, event() {}, end }, { env: "peer" }); scheduler.advance(0);
    const replacement = createMockHost({ scenario: "demo", scheduler, environmentId: "peer" });
    const { addPeer } = router; addPeer("peer", replacement); scheduler.advance(0); await flush();
    expect(end).toHaveBeenCalledWith("environment_offline", undefined);
    expect((await router.call("projects.list", {}, { env: "peer" })).length).toBeGreaterThan(0);
    expect(router.peers()).toEqual([{ environmentId: "peer", status: replacement.status }]);
    changes.mockClear(); peer.simulateReconnect(); scheduler.advance(0); expect(changes).not.toHaveBeenCalled();
    replacement.simulateReconnect(); expect(changes).toHaveBeenCalledOnce(); scheduler.advance(0); expect(changes).toHaveBeenCalledTimes(2);
    router.removePeer("peer"); expect(router.peers()).toEqual([]);
    changes.mockClear(); replacement.simulateReconnect(); scheduler.advance(0); expect(changes).not.toHaveBeenCalled();
    await expect(router.call("projects.list", {}, { env: "peer" })).rejects.toMatchObject({ wire: { reason: "environment_offline" } }); stop();
  });
});

describe("router client requests", () => {
  it("client_request_carries_origin", async () => {
    const { router, peer } = hosts();
    router.removePeer("peer"); router.addPeer("peer", peer, { name: "Peer", baseUrl: "https://peer.tail.test:444" });
    const registered = vi.spyOn(peer, "onClientRequest");
    const handler = vi.fn(async () => ({ answer: "yes" }));
    const stop = router.onClientRequest("ssh.prompt", handler);
    await registered.mock.calls[0][1]({ jobId: "job", kind: "password", text: "Password:" }, {
      requestId: "request", expiresAt: 5000, origin: { environmentId: "forged", name: "Wrong" },
    });
    expect(handler).toHaveBeenCalledWith(expect.any(Object), {
      requestId: "request", expiresAt: 5000, origin: { environmentId: "peer", name: "Peer", baseUrl: "https://peer.tail.test:444" },
    }); stop();
  });
  it("registers requests on home, existing and new peers, transforming peer editor paths and stripping blockers", async () => {
    const { router, primary, peer, scheduler } = hosts("demo", "demo");
    const asked: string[][] = [];
    const stop = router.onClientRequest("editorPreflight", async ({ paths }) => { asked.push(paths); return { blockers: [{ kind: "editor", path: `${paths[0]}/src/main.ts` }] }; });
    async function removal(env?: string) {
      const [project] = await router.call("projects.list", {}, { env });
      const tree = await router.call("worktrees.create", { projectId: project.id, fromPath: project.cwd, branch: "mc/router", base: "HEAD" }, { env });
      const removing = router.call("worktrees.remove", { projectId: project.id, path: tree.path }, { env });
      await flush(); scheduler.advance(0); await flush();
      return { tree, result: await removing };
    }
    const local = await removal(); expect(asked[0]).toEqual([local.tree.path]);
    expect(local.result).toMatchObject({ removed: false, reason: "open_editors", detail: `editor: ${local.tree.path}/src/main.ts` });
    const remote = await removal("peer"); expect(asked[1]).toEqual([`remote://peer${remote.tree.path}`]);
    expect(remote.result).toMatchObject({ removed: false, reason: "open_editors", detail: `editor: ${remote.tree.path}/src/main.ts` });
    const added = createMockHost({ scenario: "demo", scheduler, environmentId: "added" }); router.addPeer("added", added); scheduler.advance(0);
    const newRemote = await removal("added"); expect(asked[2]).toEqual([`remote://added${newRemote.tree.path}`]);
    expect(newRemote.result).toMatchObject({ detail: `editor: ${newRemote.tree.path}/src/main.ts` });
    stop();
    const unregister = vi.spyOn(peer, "onClientRequest"), homeRegister = vi.spyOn(primary, "onClientRequest");
    const sshStop = router.onClientRequest("ssh.prompt", async () => ({ answer: "yes" }));
    expect(unregister).toHaveBeenCalledWith("ssh.prompt", expect.any(Function)); expect(homeRegister).toHaveBeenCalledWith("ssh.prompt", expect.any(Function)); sshStop();
  });
  it("passes SSH requests and already environment-qualified preflight paths through unchanged", async () => {
    const { router, peer } = hosts(); const registered = vi.spyOn(peer, "onClientRequest");
    const handler = vi.fn(async (params: ClientRequests["editorPreflight"]["params"]) => ({ blockers: [{ kind: "editor" as const, path: params.paths[0] + "/file.ts" }] }));
    const stop = router.onClientRequest("editorPreflight", handler);
    const callback = registered.mock.calls[0][1]; const context = { requestId: "request", expiresAt: 5000, origin: { environmentId: "peer", name: "Peer" } };
    const params = { paths: ["remote://ssh-env/home/project"] };
    expect(await callback(params, context)).toEqual({ blockers: [{ kind: "editor", path: "remote://ssh-env/home/project/file.ts" }] });
    expect(handler).toHaveBeenCalledWith(params, context); stop();
    const ssh = vi.fn(async () => ({ answer: "yes" })); const stopSsh = router.onClientRequest("ssh.prompt", ssh);
    const request = { kind: "hostKey" as const, jobId: "job", text: "Accept host?" };
    expect(await registered.mock.calls[1][1](request, context)).toEqual({ answer: "yes" });
    expect(ssh).toHaveBeenCalledWith(request, context); stopSsh();
  });
});

describe("router queue mode", () => {
  const peerWelcome = (environmentId: string) => ({ ...welcome, environmentId });
  function queued(primary?: HostDataSource) {
    const a = connectorSetup(), b = connectorSetup();
    const router = createRouter({ primary, peerOffline: "queue" });
    router.addPeer("a", a.connector); router.addPeer("b", b.connector);
    const open = async (peer: typeof a, env: string) => peer.open(peerWelcome(env));
    const reopen = async (peer: typeof a, env: string) => { peer.clock.advance(250); return open(peer, env); };
    const close = () => { a.connector.close(); b.connector.close(); };
    return { router, a, b, open, reopen, close };
  }
  const requests = (socket: FakeSocket) => socket.frames().filter(frame => frame.t === "req");
  const subs = (socket: FakeSocket, topic: string) => socket.frames().filter(frame => frame.t === "sub" && frame.topic === topic);

  // Defect: the router ends a peer's subscription with environment_offline on the first drop, so the phone loses every live view on a network blip.
  it("queue mode keeps a peer's subscription across a drop", async () => {
    const scheduler = createManualScheduler();
    const { router, a, open, reopen, close } = queued(createMockHost({ scenario: "empty", scheduler, environmentId: "home" }));
    const events: string[] = [], end = vi.fn();
    const socket = await open(a, "a");
    router.subscribe("skills", {}, { snapshot: (_, cursor) => events.push(`snap ${cursor}`), event: (_, cursor) => events.push(`evt ${cursor}`), end }, { env: "a" });
    socket.frame({ t: "snap", id: subs(socket, "skills")[0].id, cursor: "c1", data: { skills: [], truncated: false } }); a.clock.advance();
    socket.drop(); await flush();
    expect(end).not.toHaveBeenCalled();
    const replacement = await reopen(a, "a");
    const [resumed] = subs(replacement, "skills");
    expect(resumed).toMatchObject({ cursor: "c1", env: "a" });
    replacement.frame({ t: "evt", id: resumed.id, cursor: "c2", data: { skills: [], truncated: false } }); a.clock.advance(); await flush();
    expect(events).toEqual(["snap c1", "evt c2"]); expect(end).not.toHaveBeenCalled(); close();
  });
  it("hands a call made while the peer reconnects to its connector, which sends it after welcome", async () => {
    const { router, a, open, reopen, close } = queued();
    const socket = await open(a, "a"); socket.drop(); await flush();
    expect(a.connector.status.kind).toBe("reconnecting");
    const result = router.call("projects.list", {}, { env: "a" });
    const replacement = await reopen(a, "a");
    const [req] = requests(replacement); expect(req).toMatchObject({ method: "projects.list", env: "a" });
    replacement.frame({ t: "res", id: req.id, ok: [] }); await expect(result).resolves.toEqual([]); close();
  });
  // Defect: queue mode promising in-flight replay would resend a read the daemon may already have answered, or hang its caller.
  it("a read sent before the drop rejects in queue mode", async () => {
    const { router, a, open, reopen, close } = queued();
    const socket = await open(a, "a");
    const read = router.call("projects.list", {}, { env: "a" });
    expect(requests(socket)).toHaveLength(1);
    const rejected = expect(read).rejects.toMatchObject({ kind: "disconnected", uncertain: false });
    socket.drop(); await rejected;
    const replacement = await reopen(a, "a");
    expect(requests(replacement)).toEqual([]); close();
  });
  it("leaves a command sent before the drop uncertain and resends it to its own peer only", async () => {
    const { router, a, b, open, reopen, close } = queued();
    const socketA = await open(a, "a"), socketB = await open(b, "b");
    const params = { sessionId: "s", text: "hello" };
    const sentA = router.call("sessions.send", params, { env: "a", commandId: "same" });
    const sentB = router.call("sessions.send", params, { env: "b", commandId: "same" });
    const uncertain = expect(sentA).rejects.toMatchObject({ uncertain: true });
    socketA.drop(); await uncertain;
    expect(router.outbox).toEqual([expect.objectContaining({ commandId: "same", env: "a", state: "uncertain" })]);
    const retried = router.retry("same", "a");
    const replacement = await reopen(a, "a");
    const [req] = requests(replacement); expect(req).toMatchObject({ method: "sessions.send", commandId: "same", env: "a", params });
    replacement.frame({ t: "res", id: req.id, ok: { commandId: "same" } }); await retried;
    expect(router.outbox).toEqual([]); expect(requests(socketB)).toHaveLength(1);
    socketB.frame({ t: "res", id: requests(socketB)[0].id, ok: { commandId: "same" } }); await sentB; close();
  });
  it("without a primary needs an env and reports the best peer status", async () => {
    const { router, a, b, open, close } = queued();
    const statuses = vi.fn(); router.onStatus(statuses);
    expect(router.status.kind).toBe("connecting");
    await expect(router.call("projects.list", {})).rejects.toMatchObject({ wire: { code: "bad_request", reason: "env_required", message: "Pick a machine for this call." } });
    await expect(router.retry("same")).rejects.toMatchObject({ wire: { reason: "env_required" } });
    const error = vi.fn(), end = vi.fn(); router.subscribe("skills", {}, { snapshot() {}, event() {}, error, end }); await flush();
    expect(error).toHaveBeenCalledWith(expect.objectContaining({ code: "bad_request", reason: "env_required" })); expect(end).toHaveBeenCalledExactlyOnceWith("failed", undefined);
    const socket = await open(b, "b");
    expect(router.status).toBe(b.connector.status); expect(statuses).toHaveBeenLastCalledWith(b.connector.status);
    socket.drop(); await flush(); expect(router.status).toBe(a.connector.status);
    await open(a, "a"); expect(router.status).toMatchObject({ kind: "open", welcome: { environmentId: "a" } });
    router.removePeer("a"); router.removePeer("b"); expect(router.status).toMatchObject({ kind: "failed", reason: "no_machines" }); close();
  });
});
