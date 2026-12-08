import Foundation

enum GalleryAPIError: LocalizedError {
    case notConfigured
    case invalidURL
    case http(status: Int, message: String)
    case decoding(String)

    var errorDescription: String? {
        switch self {
        case .notConfigured:
            return "No backend configured yet. Set the backend URL in Settings."
        case .invalidURL:
            return "Invalid request URL."
        case .http(_, let message):
            return message
        case .decoding(let message):
            return "Could not read the server's response: \(message)"
        }
    }
}

/// Typed API calls for the app. Every request goes through the Rust core
/// (`NyxCoreBridge.shared`): it holds the session token, retries dropped
/// connections, caches short-lived reads, reads error bodies and streams
/// uploads. This file only encodes request bodies and decodes replies into
/// the Swift models the views use.
final class GalleryAPIClient {
    static let shared = GalleryAPIClient()

    private let decoder: JSONDecoder
    private let encoder: JSONEncoder

    private init() {
        decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
    }

    private var core: NyxCore { NyxCoreBridge.shared }

    // MARK: Token

    var authToken: String? {
        get { core.token() }
        set { core.setToken(token: newValue) }
    }

    var isAuthenticated: Bool { authToken != nil }

    // MARK: Calling the core

    /// Runs a core call. A dropped connection usually means the tunnel URL
    /// rotated, so the origin is refreshed and the call tried once more.
    private func call<T>(_ op: @escaping (NyxCore) async throws -> T) async throws -> T {
        guard !LiveConfigService.shared.currentOrigin.isEmpty else { throw GalleryAPIError.notConfigured }
        do {
            return try await op(core)
        } catch let error as CoreError {
            if case .Network = error {
                await LiveConfigService.shared.refresh()
                do { return try await op(core) } catch { throw Self.mapped(error) }
            }
            throw Self.mapped(error)
        }
    }

    static func mapped(_ error: Error) -> Error {
        guard let e = error as? CoreError else { return error }
        switch e {
        case .Server(let status, let message): return GalleryAPIError.http(status: Int(status), message: message)
        case .Unauthorized: return GalleryAPIError.http(status: 401, message: "Please sign in again.")
        case .Network(let message): return GalleryAPIError.http(status: 0, message: message)
        case .Decoding(let message): return GalleryAPIError.decoding(message)
        }
    }

    private func decode<T: Decodable>(_ data: Data) throws -> T {
        do {
            return try decoder.decode(T.self, from: data)
        } catch {
            throw GalleryAPIError.decoding(String(describing: error))
        }
    }

    // MARK: Requests

    @discardableResult
    func requestJSON<T: Decodable>(_ path: String, method: String = "GET", query: [String: String]? = nil, requiresAuth: Bool = true) async throws -> T {
        let data = try await call { try await $0.request(method: method, path: path, query: query ?? [:], jsonBody: nil) }
        return try decode(data)
    }

    /// GET through the core's response cache, fresh for `ttl` seconds.
    @discardableResult
    func requestJSONCached<T: Decodable>(_ path: String, query: [String: String]? = nil, ttl: TimeInterval, requiresAuth: Bool = true) async throws -> T {
        let data = try await call { try await $0.requestCached(path: path, query: query ?? [:], ttlSeconds: ttl) }
        return try decode(data)
    }

    @discardableResult
    func requestJSON<T: Decodable, B: Encodable>(_ path: String, method: String = "POST", body: B, query: [String: String]? = nil, requiresAuth: Bool = true) async throws -> T {
        let bodyData = try encoder.encode(body)
        let data = try await call { try await $0.request(method: method, path: path, query: query ?? [:], jsonBody: bodyData) }
        return try decode(data)
    }

    func requestVoid(_ path: String, method: String, query: [String: String]? = nil, requiresAuth: Bool = true) async throws {
        _ = try await call { try await $0.request(method: method, path: path, query: query ?? [:], jsonBody: nil) }
    }

    // MARK: Uploads and downloads

    enum MultipartFileSource {
        case data(Data)
        /// A file on disk, streamed by the core rather than read into memory.
        case fileURL(URL)
    }

    struct MultipartFile {
        var fieldName: String
        var fileName: String
        var mimeType: String
        var source: MultipartFileSource
    }

    @discardableResult
    func upload<T: Decodable>(_ path: String, fields: [String: String], file: MultipartFile, requiresAuth: Bool = true) async throws -> T {
        let form: FormFile
        switch file.source {
        case .data(let d): form = FormFile(fieldName: file.fieldName, fileName: file.fileName, mimeType: file.mimeType, path: nil, data: d)
        case .fileURL(let url): form = FormFile(fieldName: file.fieldName, fileName: file.fileName, mimeType: file.mimeType, path: url.path, data: nil)
        }
        let data = try await call { try await $0.upload(path: path, fields: fields, file: form) }
        return try decode(data)
    }

    /// Replaces a picture post's image with the file at `fileURL` (checked
    /// and streamed by the Rust core).
    func replaceMediaImage(mediaId: Int, fileURL: URL) async throws -> MediaItem {
        let data = try await call { try await $0.replaceMediaImage(mediaId: Int64(mediaId), filePath: fileURL.path) }
        let response: MediaResponse = try decode(data)
        return response.media
    }

    /// Downloads a file (data export, zips) through the core.
    func download(_ path: String, requiresAuth: Bool = true) async throws -> Data {
        try await downloadData(method: "GET", path: path, body: nil)
    }

    func downloadPOST<B: Encodable>(_ path: String, body: B, requiresAuth: Bool = true) async throws -> Data {
        try await downloadData(method: "POST", path: path, body: try encoder.encode(body))
    }

    private func downloadData(method: String, path: String, body: Data?) async throws -> Data {
        let dest = FileManager.default.temporaryDirectory.appendingPathComponent("dl-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dest) }
        _ = try await call { try await $0.downloadToFile(method: method, path: path, jsonBody: body, destination: dest.path) }
        return try Data(contentsOf: dest, options: .mappedIfSafe)
    }

    /// Any absolute URL (images, playlists), with the session token when
    /// it's this server.
    func fetch(_ url: URL, timeout: TimeInterval = 20) async throws -> Data {
        do {
            return try await core.fetchUrl(url: url.absoluteString, timeoutSeconds: timeout)
        } catch {
            throw Self.mapped(error)
        }
    }

    // MARK: Background transfers

    /// Requests for iOS background transfers. Uploads and downloads that
    /// must keep going while the app is suspended can only run on the
    /// system's background URLSession, so `BackgroundUploadManager` and
    /// `BackgroundDownloadManager` build them here (same origin and token
    /// as the core).
    func baseRequest(path: String, method: String, query: [String: String]?, requiresAuth: Bool) throws -> URLRequest {
        let origin = LiveConfigService.shared.currentOrigin
        guard !origin.isEmpty else { throw GalleryAPIError.notConfigured }
        guard var components = URLComponents(string: origin + path) else { throw GalleryAPIError.invalidURL }
        if let query, !query.isEmpty {
            components.queryItems = query.map { URLQueryItem(name: $0.key, value: $0.value) }
        }
        guard let url = components.url else { throw GalleryAPIError.invalidURL }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if let token = authToken {
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }
        return request
    }

    /// Error check for a background transfer's reply.
    func validate(_ response: URLResponse, data: Data) throws {
        guard let http = response as? HTTPURLResponse, !(200...299).contains(http.statusCode) else { return }
        let detail = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["detail"] as? String
        throw GalleryAPIError.http(status: http.statusCode, message: detail ?? "Request failed (\(http.statusCode)).")
    }
}

struct EmptyBody: Encodable {}
