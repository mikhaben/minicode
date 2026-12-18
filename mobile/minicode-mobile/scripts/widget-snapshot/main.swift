import Foundation

func check(_ condition: Bool, _ message: String) {
  if !condition {
    FileHandle.standardError.write("widget snapshot: \(message)\n".data(using: .utf8)!)
    exit(1)
  }
}

let path = CommandLine.arguments[1]
guard let json = try? String(contentsOfFile: path, encoding: .utf8), var snapshot = WidgetSnapshot.decode(json) else {
  FileHandle.standardError.write("widget snapshot: \(path) does not decode as a v1 snapshot\n".data(using: .utf8)!)
  exit(1)
}
check(snapshot.sessions.map(\.id) == ["needs-new", "needs-old", "failed", "unseen", "working"], "order \(snapshot.sessions.map(\.id))")
check(snapshot.sortedSessions().map(\.id) == snapshot.sessions.map(\.id), "Swift order differs from the app's")
check(snapshot.counts == WidgetCounts(needs: 2, failed: 1, finished: 1, working: 1), "counts \(snapshot.counts)")
check(snapshot.machines.first?.logins.first?.windows.map(\.short) == ["s", "w", "f"], "windows")
check(snapshot.machines.first?.logins.first?.note == nil, "a login with rings carries a note")
let noted = json.replacingOccurrences(of: #""plan": "Ultra""#, with: #""plan": "Ultra", "note": "Subscription paused""#)
check(WidgetSnapshot.decode(noted)?.machines.first?.logins.first?.note == "Subscription paused", "a login's note is not decoded")

let later = snapshot.sessions[0].updatedAt + 60_000
snapshot.apply(push: PushPatch(machine: "mac", session: "needs-new", title: "Session needs-new", status: .finished), now: later)
check(snapshot.counts == WidgetCounts(needs: 1, failed: 1, finished: 2, working: 1), "patched counts \(snapshot.counts)")
check(snapshot.sessions.map(\.id) == ["needs-old", "failed", "needs-new", "unseen", "working"], "patched order \(snapshot.sessions.map(\.id))")
check(snapshot.sessions[2].detail == nil, "a finished session keeps its approval text")

snapshot.apply(push: PushPatch(machine: "mac", session: "new", title: "New session", status: .needs), now: later + 1)
check(snapshot.sessions.first?.id == "new" && snapshot.counts.needs == 2, "an unknown session's push is not inserted first")
check(WidgetSnapshot.decode(snapshot.encoded() ?? "") == snapshot, "encode and decode differ")
check(WidgetSnapshot.decode(#"{"v":2}"#) == nil, "a newer version decodes")

let expoAlert: [AnyHashable: Any] = ["aps": ["mutable-content": 1], "body": ["environmentId": "mac", "sessionId": "s1", "status": "failed"]]
check(PushPatch(userInfo: expoAlert, title: "Fix it").map { [$0.machine, $0.session, $0.title, $0.status.rawValue] } == ["mac", "s1", "Fix it", "failed"], "an Expo alert's body-nested data is not read")
check(PushPatch(userInfo: ["environmentId": "mac", "sessionId": "s1", "status": "failed"], title: "") == nil, "data outside body is read")
check(PushPatch(userInfo: ["body": ["environmentId": "mac", "sessionId": "s1"]], title: "") == nil, "a push without a status patches")
check(PushPatch(userInfo: ["body": ["environmentId": "mac", "sessionId": "s1", "status": "working"]], title: "") == nil, "a working push patches")
print("widget snapshot: ok")
