import ActivityKit
import Combine
import Foundation

/// Mirrors BackgroundUploadManager's progress into one Live Activity:
/// started with the first file, updated as bytes move (at most every 2%),
/// ended a few seconds after the last file finishes.
@available(iOS 16.2, *)
@MainActor
final class UploadActivityController {
    static let shared = UploadActivityController()

    private var activity: Activity<UploadActivityAttributes>?
    private var bag: Set<AnyCancellable> = []
    private var lastSent = -1.0
    private var peakFiles = 0

    func start() {
        guard bag.isEmpty else { return }
        BackgroundUploadManager.shared.$progress
            .receive(on: DispatchQueue.main)
            .sink { [weak self] progress in self?.changed(progress) }
            .store(in: &bag)
    }

    private func changed(_ progress: [String: Double]) {
        guard ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        if progress.isEmpty {
            finish()
            return
        }
        peakFiles = max(peakFiles, progress.count)
        let avg = progress.values.reduce(0, +) / Double(progress.count)
        let done = peakFiles - progress.count
        let overall = min(1, (Double(done) + avg * Double(progress.count)) / Double(max(peakFiles, 1)))
        let state = UploadActivityAttributes.ContentState(
            progress: overall,
            filesLeft: progress.count,
            finished: false,
            message: progress.count == 1 ? "Uploading 1 file" : "Uploading \(progress.count) files"
        )
        if let activity {
            guard abs(overall - lastSent) >= 0.02 else { return }
            lastSent = overall
            Task { await activity.update(ActivityContent(state: state, staleDate: Date().addingTimeInterval(120))) }
        } else {
            lastSent = overall
            activity = try? Activity.request(
                attributes: UploadActivityAttributes(startedAt: Date()),
                content: ActivityContent(state: state, staleDate: Date().addingTimeInterval(120)),
                pushType: nil
            )
        }
    }

    private func finish() {
        guard let activity else { return }
        let files = peakFiles
        self.activity = nil
        peakFiles = 0
        lastSent = -1
        let state = UploadActivityAttributes.ContentState(progress: 1, filesLeft: 0, finished: true, message: files == 1 ? "Upload finished" : "\(files) uploads finished")
        Task {
            await activity.end(ActivityContent(state: state, staleDate: nil), dismissalPolicy: .after(Date().addingTimeInterval(8)))
        }
    }
}
