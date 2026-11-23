import Foundation
import WidgetKit

/// Keeps the home-screen widget current: the Rust core writes the snapshot
/// (widget.json + posters) into the App Group, then WidgetKit reloads.
/// Called when the app goes to the background and after launch.
enum WidgetRefresher {
    private static var running = false

    @MainActor
    static func refresh() {
        guard !running else { return }
        running = true
        let dir = AppGroup.widgetDirectory.path
        Task.detached(priority: .utility) {
            _ = try? await NyxCoreBridge.shared.refreshWidget(directory: dir)
            await MainActor.run {
                WidgetCenter.shared.reloadAllTimelines()
                running = false
            }
        }
    }
}
