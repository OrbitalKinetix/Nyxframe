import Foundation

/// The test account the simulators use (an admin account made only for testing). Each test
/// class signs it in fresh from the runner's NYX_TEST_USER / NYX_TEST_PASSWORD (GitHub
/// secrets, never printed), falling back to a stored session in NYX_UI_TOKEN; `reset()` undoes
/// what pressing every button can leave behind, so runs start from the same state and no real
/// account keeps a follow, block or like from it.
enum TestAccount {
    static let origin: String = {
        let o = ProcessInfo.processInfo.environment["NYX_UI_ORIGIN"] ?? ""
        return o.isEmpty ? "https://gallery.xenusanimations.studio" : o
    }()
    private static var cached: String?

    static func token() -> String {
        if let t = cached { return t }
        let env = ProcessInfo.processInfo.environment
        var t = env["NYX_UI_TOKEN"] ?? ""
        if let u = env["NYX_TEST_USER"], let p = env["NYX_TEST_PASSWORD"], !u.isEmpty, !p.isEmpty,
           let fresh = call("POST", "/api/auth/login", body: ["username": u, "password": p], token: nil)?["token"] as? String,
           !fresh.isEmpty {
            t = fresh
        }
        cached = t
        return t
    }

    /// After the sign-out test: the next test signs in again.
    static func forget() { cached = nil }

    @discardableResult
    static func call(_ method: String, _ path: String, body: [String: Any]? = nil, token: String?) -> [String: Any]? {
        guard let url = URL(string: origin + path) else { return nil }
        var r = URLRequest(url: url)
        r.httpMethod = method
        r.timeoutInterval = 20
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.setValue("application/json", forHTTPHeaderField: "Accept")
        if let token, !token.isEmpty { r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if let body { r.httpBody = try? JSONSerialization.data(withJSONObject: body) }
        let done = DispatchSemaphore(value: 0)
        var out: [String: Any]?
        URLSession.shared.dataTask(with: r) { data, _, _ in
            if let data { out = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] }
            done.signal()
        }.resume()
        _ = done.wait(timeout: .now() + 25)
        return out
    }

    /// Undo blocks, mutes, restricts, follows and likes. Returns what was undone.
    @discardableResult
    static func reset() -> [String] {
        let t = token()
        guard !t.isEmpty else { return ["no session"] }
        var undone: [String] = []
        if let blocks = call("GET", "/api/me/blocks", token: t)?["blocks"] as? [[String: Any]] {
            for b in blocks {
                guard let kind = b["kind"] as? String, let id = (b["user"] as? [String: Any])?["id"] as? Int else { continue }
                call("POST", "/api/users/\(id)/block", body: ["kind": kind, "active": false], token: t)
                undone.append("\(kind) \(id)")
            }
        }
        let me = call("GET", "/api/me", token: t)
        let myId = ((me?["user"] as? [String: Any])?["id"] as? Int) ?? (me?["id"] as? Int)
        if let myId, let users = call("GET", "/api/users/\(myId)/following", token: t)?["users"] as? [[String: Any]] {
            for u in users {
                guard let id = u["id"] as? Int else { continue }
                call("POST", "/api/users/\(id)/follow", body: ["following": false], token: t)
                undone.append("follow \(id)")
            }
        }
        if let media = call("GET", "/api/me/likes?limit=100", token: t)?["media"] as? [[String: Any]] {
            for m in media {
                guard let id = m["id"] as? Int else { continue }
                call("POST", "/api/media/\(id)/like", body: ["liked": false], token: t)
                undone.append("like \(id)")
            }
        }
        return undone
    }
}
