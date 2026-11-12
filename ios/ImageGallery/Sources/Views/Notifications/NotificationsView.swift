import SwiftUI

struct NotificationsView: View {
    @StateObject private var viewModel = NotificationsViewModel()
    @EnvironmentObject private var unreadCounts: UnreadCountsService

    var body: some View {
        List {
            if let errorMessage = viewModel.errorMessage {
                InlineErrorView(message: errorMessage) { await viewModel.load() }
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
            }
            if viewModel.isLoading && viewModel.items.isEmpty {
                SkeletonRowList()
            } else {
                // Split into what's new since you last looked and what you
                // already saw, so the eye lands on the unread rows first.
                let unread = viewModel.items.filter { $0.readAt == nil }
                let earlier = viewModel.items.filter { $0.readAt != nil }
                if !unread.isEmpty {
                    Section {
                        rows(unread)
                    } header: {
                        sectionHeader("New")
                    }
                }
                if !earlier.isEmpty {
                    Section {
                        rows(earlier)
                    } header: {
                        sectionHeader("Earlier")
                    }
                }
            }
        }
        .listStyle(.plain)
        .nyxScreen()
        .toolbar {
            if viewModel.unreadCount > 0 {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        Task {
                            await viewModel.markAllRead()
                            await unreadCounts.refresh()
                        }
                    } label: {
                        Label("Mark all read", systemImage: "checkmark.circle")
                    }
                }
            }
        }
        .overlay {
            if viewModel.items.isEmpty && !viewModel.isLoading {
                ContentUnavailableCompat(title: "You're all caught up", systemImage: "bell.slash", hint: "Follows, comments and reactions land here.")
            }
        }
        .refreshable { await viewModel.load() }
        .task {
            await viewModel.load()
            await unreadCounts.refresh()
        }
    }

    private func rows(_ items: [NotificationItem]) -> some View {
        ForEach(items) { item in
            NavigationLink(destination: destination(for: item)) {
                NotificationRow(item: item, text: viewModel.text(for: item))
            }
            .listRowSeparatorTint(Nyx.hairline)
            .simultaneousGesture(TapGesture().onEnded {
                Task {
                    await viewModel.markRead(item)
                    await unreadCounts.refresh()
                }
            })
        }
    }

    private func sectionHeader(_ title: String) -> some View {
        HStack(spacing: 8) {
            Text(title.uppercased())
                .font(Nyx.eyebrow)
                .tracking(2)
                .foregroundStyle(title == "New" ? Color.accentColor : Nyx.mist)
            Rectangle().fill(Nyx.hairline).frame(height: 1)
        }
    }

    @ViewBuilder
    private func destination(for item: NotificationItem) -> some View {
        if let mediaId = item.mediaId {
            MediaDetailView(mediaId: mediaId)
        } else if let username = item.actorUsername {
            ProfileView(username: username)
        } else {
            EmptyView()
        }
    }
}

/// Richer replacement for the old plain-text + unread-dot row — surfaces the
/// actor's avatar (previously fetched but never rendered here) with a
/// kind-colored badge, plus a media thumbnail preview when the notification
/// is about a specific post, matching the activity-feed pattern most social
/// apps use instead of a flat text list.
private struct NotificationRow: View {
    let item: NotificationItem
    let text: String

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            ZStack(alignment: .bottomTrailing) {
                AvatarView(
                    urlString: item.actorAvatarUrl,
                    fallbackInitial: String((item.actorDisplayName ?? item.actorUsername ?? "?").prefix(1)),
                    size: 44
                )
                Image(systemName: kind.icon)
                    .font(.system(size: 9, weight: .bold))
                    .foregroundStyle(.white)
                    .padding(5)
                    .background(kind.tint, in: Circle())
                    .overlay(Circle().strokeBorder(Nyx.skyTop, lineWidth: 2))
                    .shadow(color: kind.tint.opacity(0.7), radius: 5)
                    .offset(x: 4, y: 4)
            }

            VStack(alignment: .leading, spacing: 3) {
                Text(text)
                    .font(.subheadline)
                    .fontWeight(item.readAt == nil ? .semibold : .regular)
                    .foregroundStyle(item.readAt == nil ? Nyx.ink : Nyx.mist)
                if item.createdAt != nil {
                    Text(DateFormatting.relative(item.createdAt).uppercased()).font(Nyx.mono(10)).foregroundStyle(Nyx.dim)
                }
            }

            Spacer(minLength: 4)

            if let thumbUrlString = item.mediaThumbUrl, let url = URL(string: thumbUrlString) {
                CachedAsyncImage(url: url) { phase in
                    if case .success(let image) = phase {
                        image.resizable().scaledToFill()
                    } else {
                        Color.white.opacity(0.06)
                    }
                }
                .frame(width: 44, height: 44)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Nyx.hairline))
            } else if item.readAt == nil {
                Circle().fill(Color.accentColor).frame(width: 8, height: 8).nyxGlow(.accentColor, radius: 5).padding(.top, 6)
            }
        }
        .padding(.vertical, 2)
        .listRowBackground(
            item.readAt == nil
                ? AnyView(LinearGradient(colors: [Color.accentColor.opacity(0.14), .clear], startPoint: .leading, endPoint: .trailing)
                    .overlay(alignment: .leading) { Rectangle().fill(Color.accentColor).frame(width: 2) })
                : AnyView(Color.clear)
        )
    }

    private var kind: NotificationKindStyle { NotificationKindStyle(item.kind) }
}

private struct NotificationKindStyle {
    let icon: String
    let tint: Color

    init(_ kind: String) {
        switch kind {
        case "follow": icon = "person.fill.badge.plus"; tint = Nyx.cyan
        case "friend_request": icon = "person.badge.clock.fill"; tint = Nyx.ember
        case "friend_accept": icon = "person.2.fill"; tint = Nyx.cyan
        case "comment": icon = "bubble.left.fill"; tint = .accentColor
        case "reply": icon = "arrowshape.turn.up.left.fill"; tint = .accentColor
        case "mention": icon = "at"; tint = Nyx.ember
        case "reaction": icon = "face.smiling.fill"; tint = .accentColor
        case "message": icon = "message.fill"; tint = Nyx.cyan
        case "saved_search": icon = "magnifyingglass"; tint = Nyx.violet
        case "playlist_import": icon = "list.and.film"; tint = .accentColor
        default: icon = "bell.fill"; tint = Nyx.dim
        }
    }
}
