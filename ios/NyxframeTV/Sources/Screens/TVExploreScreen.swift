import SwiftUI

/// Explore (Prism, 2026-12-20): Browse, Trending, Channels and Night
/// Gallery under one tab, picked with a slanted switch at the top. The
/// place shown is `TVTabRouter.explore`, so "Channels" buttons elsewhere
/// (Home) land here on the right place.
struct TVExploreScreen: View {
    @EnvironmentObject private var tabs: TVTabRouter

    private struct Place: Identifiable {
        let id: TVTab
        let title: String
        let symbol: String
    }

    private static let places = [
        Place(id: .discover, title: "Browse", symbol: "square.grid.2x2"),
        Place(id: .trending, title: "Trending", symbol: "chart.line.uptrend.xyaxis"),
        Place(id: .channels, title: "Channels", symbol: "tv"),
        Place(id: .nightGallery, title: "Night Gallery", symbol: "moon.stars.fill"),
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 22) {
                ForEach(Self.places) { place in
                    Button { tabs.selection = place.id } label: { Label(place.title, systemImage: place.symbol) }
                        .tvChip(selected: tabs.explore == place.id)
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 80)
            .padding(.top, 20)
            .padding(.bottom, 10)
            .focusSection()
            Group {
                switch tabs.explore {
                case .trending: TrendingScreen()
                case .channels: ChannelsScreen()
                case .nightGallery: TVNightGalleryDoor()
                default: DiscoverScreen()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .tvScreenBackground()
    }
}

/// Night Gallery takes the whole screen, so Explore shows its door: one
/// slanted panel to step through.
private struct TVNightGalleryDoor: View {
    @EnvironmentObject private var navigator: TVNavigator

    var body: some View {
        VStack(alignment: .leading, spacing: 34) {
            Spacer(minLength: 0)
            Button { navigator.push(.nightGallery(query: "")) } label: {
                ZStack(alignment: .bottomLeading) {
                    LinearGradient(colors: [TVTheme.glow, TVTheme.glowAlt, TVTheme.skyTop], startPoint: .topLeading, endPoint: .bottomTrailing)
                    TVNightSky().opacity(0.8)
                    VStack(alignment: .leading, spacing: 12) {
                        Image(systemName: "moon.stars.fill").font(.system(size: 64)).foregroundStyle(TVTheme.cyan)
                        Text("NIGHT GALLERY").font(.system(size: 64, weight: .black)).tracking(8)
                        Text("A slow, quiet slideshow of the whole gallery. Left and right step through, any other press shows the details.")
                            .font(.callout).foregroundStyle(TVTheme.mist).frame(maxWidth: 900, alignment: .leading)
                    }
                    .padding(.leading, TVPrism.lean + 40)
                    .padding(.bottom, 50)
                }
                .frame(height: 520)
            }
            .buttonStyle(TVPrismCardStyle(cut: 60))
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 80)
        .focusSection()
    }
}
