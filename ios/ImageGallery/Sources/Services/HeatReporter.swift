import Foundation

/// Feeds one viewing session into the replay heatmap. The counting rules
/// and the upload live in the Rust core (`HeatSession` / `flushHeat`); this
/// only forwards the player's position and sends every 90 s and at the end.
final class HeatReporter {
    private let mediaId: Int64
    private let session = HeatSession()
    private var timer: Task<Void, Never>?

    init(mediaId: Int) {
        self.mediaId = Int64(mediaId)
    }

    func start() {
        guard timer == nil else { return }
        timer = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 90_000_000_000)
                guard !Task.isCancelled, let self else { return }
                await self.flush()
            }
        }
    }

    /// Call on each player time update.
    func tick(position: Double, duration: Double, playing: Bool) {
        session.tick(position: position, duration: duration, playing: playing)
    }

    func flush() async {
        _ = await NyxCoreBridge.shared.flushHeat(mediaId: mediaId, session: session)
    }

    /// Stops the timer and sends what's left.
    func stop() {
        timer?.cancel()
        timer = nil
        let (id, s) = (mediaId, session)
        Task { _ = await NyxCoreBridge.shared.flushHeat(mediaId: id, session: s) }
    }
}
