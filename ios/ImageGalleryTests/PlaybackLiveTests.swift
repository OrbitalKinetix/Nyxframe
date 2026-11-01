import AVFoundation
import XCTest
@testable import ImageGallery

/// Plays a real public video from the live server the way the app does
/// (VideoPlayerController: preflight through the Rust core, then AVPlayer)
/// and reports how far it gets. Run by the "iOS playback check" workflow.
@MainActor
final class PlaybackLiveTests: XCTestCase {
    private func fileURL(_ id: Int) async throws -> String {
        let (data, _) = try await URLSession.shared.data(from: URL(string: "https://gallery.xenusanimations.studio/api/media/\(id)")!)
        let json = try JSONSerialization.jsonObject(with: data) as! [String: Any]
        return (json["media"] as! [String: Any])["url"] as! String
    }

    private func hlsURL(_ file: String, quality: String) -> URL {
        var c = URLComponents(string: file)!
        c.path = String(c.path.dropLast("/file".count)) + "/hls/\(quality)/playlist.m3u8"
        return c.url!
    }

    private func watch(_ label: String, player: () -> AVPlayer?, error: () -> String?, seconds: Int = 60) async -> Bool {
        for i in 0..<(seconds * 2) {
            try? await Task.sleep(nanoseconds: 500_000_000)
            let p = player()
            let t = p?.currentTime().seconds ?? -1
            if i % 4 == 0 || t > 0.5 {
                print("[\(label)] t=\(String(format: "%.1f", Double(i) / 2))s player=\(p != nil) item=\(p?.currentItem?.status.rawValue ?? -1) tcs=\(p?.timeControlStatus.rawValue ?? -1) wait=\(p?.reasonForWaitingToPlay?.rawValue ?? "-") time=\(t) itemErr=\(p?.currentItem?.error?.localizedDescription ?? "-") ctrlErr=\(error() ?? "-")")
                if let log = p?.currentItem?.errorLog()?.events.last { print("[\(label)]   errorLog: \(log.errorStatusCode) \(log.errorDomain) \(log.errorComment ?? "")") }
            }
            if t > 0.5 { return true }
        }
        return false
    }

    func testControllerPlays1080p() async throws {
        let file = try await fileURL(4380)
        let c = VideoPlayerController(url: hlsURL(file, quality: "1080p"), mediaId: 4380, quality: "1080p")
        c.startIfNeeded()
        let ok = await watch("controller-1080p", player: { c.player }, error: { c.errorMessage })
        XCTAssertTrue(ok, "VideoPlayerController never started playing 1080p")
    }

    func testControllerPlaysOriginal() async throws {
        let file = try await fileURL(4380)
        let c = VideoPlayerController(url: hlsURL(file, quality: "original"), mediaId: 4380, quality: "original")
        c.startIfNeeded()
        let ok = await watch("controller-original", player: { c.player }, error: { c.errorMessage })
        XCTAssertTrue(ok, "VideoPlayerController never started playing original")
    }

    func testPlainAVPlayerPlays1080p() async throws {
        let file = try await fileURL(4380)
        let p = AVPlayer(url: hlsURL(file, quality: "1080p"))
        p.isMuted = true
        p.play()
        let ok = await watch("plain-1080p", player: { p }, error: { nil })
        XCTAssertTrue(ok, "Plain AVPlayer never started playing 1080p")
    }
}
