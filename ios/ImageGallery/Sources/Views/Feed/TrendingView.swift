import SwiftUI

struct TrendingView: View {
    @State private var items: [MediaItem] = []
    @State private var days = 7
    @State private var isLoading = true
    @State private var errorMessage: String?
    @EnvironmentObject private var session: SessionStore


    var body: some View {
        ScrollView {
          VStack(alignment: .leading, spacing: 18) {
            NyxMasthead(kicker: "The chart · \(Nyx.dateline())", title: "Trending", subtitle: "What's catching eyes right now.")
            NyxSegmented(selection: $days, options: [(1, "24 hours"), (7, "7 days"), (30, "30 days")])
                .padding(.horizontal, 20)
                .onChange(of: days) { _ in
                    Task { await load() }
                }

            if let errorMessage {
                InlineErrorView(message: errorMessage) { await load() }
            }

            NyxMediaGrid(items: items)

            if items.isEmpty && !isLoading {
                // Same reasoning as the web page: the default window is
                // the shortest one, so on a quiet week the usual way to
                // land here is an empty screen while a wider window is
                // full. Offer the widening rather than stating the fact.
                ContentUnavailableCompat(
                    title: "Nothing trending yet",
                    systemImage: "flame",
                    hint: days == 30
                        ? "Nothing has picked up views or likes in this period."
                        : "Nothing has picked up views or likes in this window."
                ) {
                    if days != 30 {
                        Button("Look at the last 30 days") { days = 30 }
                            .buttonStyle(CinemaPillStyle())
                    }
                }
                .padding(.top, 60)
            }

            LeaderboardSection()
                .padding(.top, 8)
          }
          .padding(.vertical, 8)
        }
        .navigationBarTitleDisplayMode(.inline)
        .nyxScreen()
        .refreshable { await load() }
        .task { await load() }
        .overlay {
            if isLoading && items.isEmpty {
                ProgressView()
            }
        }
    }

    private func load() async {
        let requestedDays = days
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            let fetched = try await GalleryAPIClient.shared.trendingMedia(days: requestedDays)
            // Discard a response for a window the user has since changed away
            // from — rapid segment taps could otherwise let an older request
            // land after a newer one and show the wrong window's results.
            guard requestedDays == days else { return }
            items = fetched
        } catch {
            guard requestedDays == days else { return }
            errorMessage = error.localizedDescription
        }
    }
}

/// "Top creators" ranking, shown below the trending grid — same relationship
/// the web app's TrendingPage.jsx has (a Leaderboard section under the
/// trending posts). Self-contained fetch/state, same pattern as
/// `SpotlightCarousel`.
private struct LeaderboardSection: View {
    @State private var entries: [LeaderboardEntry] = []
    @State private var window = "30d"
    @State private var isLoading = true

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            NyxIndexHeader(kicker: "Hall of fame", title: "Top creators")
            NyxSegmented(selection: $window, options: [("7d", "7d"), ("30d", "30d"), ("all", "All time")])
                .padding(.horizontal, 20)
                .onChange(of: window) { _ in Task { await load() } }

            if isLoading {
                ProgressView().frame(maxWidth: .infinity).padding()
            } else if entries.isEmpty {
                Text("No creator activity in this window yet.")
                    .font(.system(size: 15, design: .serif))
                    .italic()
                    .foregroundStyle(Nyx.mist)
                    .padding(.horizontal, 20)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(entries.enumerated()), id: \.element.id) { index, entry in
                        NavigationLink(destination: ProfileView(username: entry.username)) {
                            HStack(spacing: 10) {
                                Text("\(index + 1)")
                                    .font(.system(size: 26, weight: .black, design: .serif))
                                    .foregroundStyle(index < 3 ? AnyShapeStyle(Nyx.neon()) : AnyShapeStyle(Nyx.dim))
                                    .frame(width: 34, alignment: .leading)
                                CinemaAvatar(url: entry.userAvatarUrl, name: entry.displayName ?? entry.username, size: 36, ring: index == 0)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(entry.displayName ?? entry.username)
                                        .font(.system(size: 16, weight: .semibold, design: .serif))
                                        .foregroundStyle(Nyx.ink)
                                        .lineLimit(1)
                                    Text("\(CinemaFormat.compact(entry.totalViews)) VIEWS · \(CinemaFormat.compact(entry.totalLikes)) LIKES")
                                        .font(Nyx.mono(9))
                                        .foregroundStyle(Nyx.mist)
                                }
                                Spacer()
                            }
                            .padding(.horizontal, 16)
                            .padding(.vertical, 10)
                            .overlay(alignment: .bottom) { Rectangle().fill(Nyx.hairline).frame(height: 1).padding(.leading, 66) }
                        }
                        .buttonStyle(.plain)
                    }
                }
                .nyxGlass(radius: Nyx.Radius.panel)
                .padding(.horizontal, 16)
            }
        }
        .task { await load() }
    }

    private func load() async {
        let requestedWindow = window
        isLoading = true
        do {
            let fetched = try await GalleryAPIClient.shared.leaderboard(window: requestedWindow)
            guard requestedWindow == window else { return }
            entries = fetched
        } catch {
            guard requestedWindow == window else { return }
            entries = []
        }
        isLoading = false
    }
}
