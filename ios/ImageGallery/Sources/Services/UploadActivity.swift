import ActivityKit
import Foundation

/// Upload progress as a Live Activity (Lock Screen + Dynamic Island). Shared
/// by the app (which starts and updates it) and NyxframeWidgets (which
/// draws it). Local updates only: no push, so it works on sideloaded
/// installs too.
@available(iOS 16.2, *)
struct UploadActivityAttributes: ActivityAttributes {
    struct ContentState: Codable, Hashable {
        /// 0...1 across every file in flight.
        var progress: Double
        var filesLeft: Int
        var finished: Bool
        var message: String
    }

    var startedAt: Date
}
