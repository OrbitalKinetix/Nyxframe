import Foundation

// Site-level reads the website shows outside the feed: the announcement
// banner, suggested people, the Apps page and the status page. Shared by
// the iPhone and Apple TV targets.

/// One app on the website's Apps page (`GET /api/projects`).
struct SiteApp: Decodable, Identifiable, Hashable {
    struct Build: Decodable, Hashable {
        var platform: String
        var version: String?
        var build: String?
        var size: Int?
        var builtAt: String?
        var downloadUrl: String?

        var platformLabel: String {
            switch platform {
            case "ios": return "iPhone"
            case "tvos": return "Apple TV"
            case "android": return "Android"
            default: return platform
            }
        }

        /// "v1.49.0 · build 12" or "v1.49.0".
        var versionLabel: String? {
            guard let version, !version.isEmpty else { return build.map { "build \($0)" } }
            if let build, !build.isEmpty { return "v\(version) · build \(build)" }
            return "v\(version)"
        }
    }

    var id: String
    var name: String
    var blurb: String?
    var website: String?
    var iconUrl: String?
    var builds: [Build]
}

/// `GET /api/status`: site health, the media drive and incident history.
struct SiteStatus: Decodable {
    struct Storage: Decodable {
        var state: String?
        var ioPressureFullPct: Double?
        var probeMs: Int?
    }

    struct Incident: Decodable, Identifiable {
        var id: Int
        var title: String?
        var description: String?
        var severity: String?
        var startedAt: String?
        var resolvedAt: String?
        var resolved: Bool?
    }

    var ok: Bool?
    var databaseReachable: Bool?
    var activeIncidentCount: Int?
    var incidents: [Incident]?
    var storage: Storage?
    var uptimeSeconds: Int?
    var serverTime: String?
}

extension GalleryAPIClient {
    /// The site-wide banner (and maintenance notice). Cached for a minute:
    /// Home asks on every visit.
    func siteAnnouncement() async throws -> SiteAnnouncement {
        try await requestJSONCached("/api/site/announcement", ttl: 60, requiresAuth: false)
    }

    /// People you might like (signed in only).
    func suggestedUsers(limit: Int = 12) async throws -> [GalleryUser] {
        let response: UsersResponse = try await requestJSONCached("/api/users/suggested", query: ["limit": String(limit)], ttl: 300)
        return response.users
    }

    /// The website's Apps page.
    func siteApps() async throws -> [SiteApp] {
        struct Response: Decodable { var apps: [SiteApp] }
        let response: Response = try await requestJSONCached("/api/projects", ttl: 300, requiresAuth: false)
        return response.apps
    }

    func siteStatus() async throws -> SiteStatus {
        try await requestJSON("/api/status", requiresAuth: false)
    }
}
