import Combine
import Foundation

@MainActor
final class NotificationsViewModel: ObservableObject {
    @Published var items: [NotificationItem] = []
    @Published var unreadCount = 0
    @Published var isLoading = false
    @Published var errorMessage: String?

    private let api = GalleryAPIClient.shared

    func load() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            let response = try await api.notifications()
            items = response.notifications
            unreadCount = response.unreadCount ?? 0
            BadgeService.setBadge(unreadCount)
        } catch {
            if !error.isCancellation { errorMessage = error.localizedDescription }
        }
    }

    func markRead(_ item: NotificationItem) async {
        guard item.readAt == nil else { return }
        do {
            try await api.markNotificationRead(id: item.id)
        } catch {
            errorMessage = "Couldn't mark as read: \(error.localizedDescription)"
            return
        }
        if let index = items.firstIndex(where: { $0.id == item.id }) {
            items[index].readAt = ISO8601DateFormatter().string(from: Date())
        }
        unreadCount = max(0, unreadCount - 1)
        BadgeService.setBadge(unreadCount)
    }

    func markAllRead() async {
        do {
            try await api.markAllNotificationsRead()
        } catch {
            errorMessage = "Couldn't mark all as read: \(error.localizedDescription)"
            return
        }
        await load()
    }

    /// The wording lives in the Rust core (shared with push and the website).
    func text(for item: NotificationItem) -> String {
        notificationText(kind: item.kind, actor: item.actorDisplayName ?? item.actorUsername,
                         mediaTitle: item.mediaTitle, preview: item.preview)
    }
}
