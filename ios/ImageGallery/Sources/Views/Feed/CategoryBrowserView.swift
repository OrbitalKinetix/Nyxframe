import SwiftUI

struct CategoryBrowserView: View {
    @State private var categories: [CategorySummary] = []
    @State private var isLoading = true

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                NyxMasthead(kicker: "Directory", title: "Departments", subtitle: "Every corner of the gallery.")
                LazyVStack(spacing: 12) {
                    ForEach(Array(categories.enumerated()), id: \.element.id) { index, category in
                        department(category, number: index + 1)
                    }
                }
                .padding(.horizontal, 16)
            }
            .padding(.vertical, 8)
        }
        .navigationBarTitleDisplayMode(.inline)
        .nyxScreen()
        .overlay {
            if isLoading { ProgressView() }
        }
        .task {
            isLoading = true
            categories = (try? await GalleryAPIClient.shared.categories()) ?? []
            isLoading = false
        }
    }

    /// One department: number, serif name (opens everything in it) and
    /// its subcategories as mono tags.
    private func department(_ category: CategorySummary, number: Int) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            NavigationLink(destination: CategoryMediaView(categoryId: category.id, title: category.name)) {
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Text(Nyx.index(number))
                        .font(Nyx.mono(11, weight: .bold))
                        .foregroundStyle(Color.accentColor)
                    Text(category.name)
                        .font(Nyx.display(24))
                        .foregroundStyle(Nyx.ink)
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                    Spacer()
                    Image(systemName: "arrow.right")
                        .font(.system(size: 13, weight: .bold))
                        .foregroundStyle(Nyx.mist)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(NyxPressStyle(scale: 0.98))
            if let subs = category.subcategories, !subs.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(subs) { subcategory in
                            NavigationLink(destination: CategoryMediaView(categoryId: category.id, subcategoryId: subcategory.id, title: subcategory.name)) {
                                NyxTag(text: subcategory.name)
                            }
                            .buttonStyle(NyxPressStyle())
                        }
                    }
                }
            }
        }
        .padding(16)
        .nyxGlass(radius: Nyx.Radius.panel)
    }
}

/// A single category's (or subcategory's) media grid — reuses `MediaCard`
/// and `FeedViewModel`'s pagination the same way `FeedView` does, just
/// pre-filtered and without the filter sheet/search/collections toolbar.
struct CategoryMediaView: View {
    let categoryId: Int
    var subcategoryId: Int?
    let title: String

    @StateObject private var viewModel = FeedViewModel()
    @EnvironmentObject private var session: SessionStore

    var body: some View {
        ScrollView {
            NyxMasthead(kicker: "Department", title: title)
                .padding(.vertical, 12)
            if let errorMessage = viewModel.errorMessage {
                InlineErrorView(message: errorMessage) { await viewModel.loadInitial() }
            }
            NyxMediaGrid(items: viewModel.items) { item in
                await viewModel.loadMoreIfNeeded(currentItem: item)
            }

            if viewModel.items.isEmpty && !viewModel.isLoading {
                ContentUnavailableCompat(title: "No media in \(title) yet", systemImage: "photo.on.rectangle.angled")
                    .padding(.top, 60)
            }
        }
        .navigationBarTitleDisplayMode(.inline)
        .nyxScreen()
        .refreshable { await viewModel.loadInitial() }
        .task {
            viewModel.categoryId = categoryId
            viewModel.subcategoryId = subcategoryId
            if viewModel.items.isEmpty {
                await viewModel.loadInitial()
            }
        }
        .overlay {
            if viewModel.isLoading && viewModel.items.isEmpty {
                ProgressView()
            }
        }
    }
}
