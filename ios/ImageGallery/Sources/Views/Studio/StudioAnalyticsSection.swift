import Charts
import SwiftUI

/// Studio's dashboard, as on the website: totals (views, likes, saves,
/// posts), new viewers over the last 30 days and the top posts.
struct StudioAnalyticsSection: View {
    let postCount: Int
    @State private var stats: CreatorStatsResponse?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            NyxIndexHeader(index: 1, kicker: "Dashboard", title: "The numbers")
                .padding(.horizontal, -20)
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 10), GridItem(.flexible(), spacing: 10)], spacing: 10) {
                CinemaStat(label: "Views", value: CinemaFormat.compact(stats?.totals.totalViews ?? 0))
                CinemaStat(label: "Likes", value: CinemaFormat.compact(stats?.totals.totalLikes ?? 0))
                CinemaStat(label: "Saves", value: CinemaFormat.compact(stats?.totals.totalSaves ?? 0))
                CinemaStat(label: "Posts", value: "\(postCount)")
            }
            if let stats {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text("\(stats.dailyNewViewers.reduce(0) { $0 + $1.newViewers })").font(Nyx.display(30)).foregroundStyle(Nyx.ink)
                        Text("NEW VIEWERS · 30 DAYS").font(Nyx.eyebrow).tracking(1.4).foregroundStyle(Nyx.mist)
                    }
                    Chart(stats.dailyNewViewers) { day in
                        BarMark(x: .value("Day", DateFormatting.parse(day.day) ?? Date(), unit: .day), y: .value("New viewers", day.newViewers))
                            .foregroundStyle(LinearGradient(colors: [Color.accentColor, Nyx.ember], startPoint: .bottom, endPoint: .top))
                            .cornerRadius(3)
                    }
                    .chartXScale(domain: Calendar.current.date(byAdding: .day, value: -29, to: Date())! ... Date())
                    .chartXAxis { AxisMarks(values: .stride(by: .day, count: 7)) { _ in AxisValueLabel(format: .dateTime.month(.abbreviated).day()) } }
                    .chartYAxis(.hidden)
                    .frame(height: 130)
                }
                .padding(14)
                .nyxGlass(radius: Nyx.Radius.panel)

                if !stats.topPosts.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("TOP POSTS").font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.mist)
                        ForEach(Array(stats.topPosts.prefix(5).enumerated()), id: \.element.id) { index, post in
                            NavigationLink { MediaDetailView(mediaId: post.id) } label: {
                                HStack(spacing: 10) {
                                    Text("\(index + 1)").font(.system(size: 24, weight: .black, design: .serif)).foregroundStyle(index == 0 ? AnyShapeStyle(Nyx.neon()) : AnyShapeStyle(Nyx.dim)).frame(width: 22)
                                    thumbnail(post.thumbUrl)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(post.title?.nilIfEmpty ?? "Untitled").font(.system(size: 15, weight: .semibold, design: .serif)).foregroundStyle(Nyx.ink).lineLimit(1)
                                        Text("\(CinemaFormat.compact(post.views)) VIEWS · \(post.likeCount) LIKES · \(post.commentCount) COMMENTS")
                                            .font(Nyx.mono(9)).foregroundStyle(Nyx.dim).lineLimit(1)
                                    }
                                    Spacer(minLength: 0)
                                }
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(14)
                    .nyxGlass(radius: Nyx.Radius.panel)
                }
            }
        }
        .task { stats = try? await GalleryAPIClient.shared.creatorStats() }
    }

    @ViewBuilder
    private func thumbnail(_ urlString: String?) -> some View {
        Group {
            if let urlString, let url = URL(string: urlString) {
                CachedAsyncImage(url: url) { phase in
                    if case .success(let image) = phase { image.resizable().scaledToFill() } else { Nyx.panel }
                }
            } else {
                Nyx.panel
            }
        }
        .frame(width: 72, height: 40)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}
