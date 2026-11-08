import SwiftUI

/// Browse: every post as a poster grid, newest first, with search and a
/// filter shelf that pins while you scroll -- the website's Browse page.
struct FeedView: View {
    @StateObject private var viewModel = FeedViewModel()
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var quickActionRouter: QuickActionRouter
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @State private var showingFilters = false
    /// Bumped by pull-to-refresh so the self-fetching rails reload too.
    @State private var railsReloadKey = 0
    @State private var isPickingRandom = false
    /// Drives navigation to the post GET /api/media/random picked --
    /// mirrors web's "Surprise me" on DiscoverPage.jsx. Two separate
    /// `@State` (not `.navigationDestination(item:)`) since that overload
    /// needs iOS 17 and this app's deployment target is 16 -- same
    /// isPresented-plus-separately-stored-value pattern MediaDetailView
    /// already uses for its "Open Original" in-app browser sheet.
    @State private var showingRandom = false
    @State private var randomMedia: MediaItem?

    private var settings: UserSettings? { session.currentUser?.userSettings }
    private var gridSpacing: CGFloat { min(Appearance.gridSpacing(settings?.columnGap), 16) }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 26, pinnedViews: [.sectionHeaders]) {
                header
                searchCapsule

                Section {
                    resultsSection
                } header: {
                    filterShelf
                }
            }
            .padding(.top, 8)
            .padding(.bottom, 24)
        }
        .nyxScreen()
        .navigationTitle("")
        .navigationBarTitleDisplayMode(.inline)
        .sheet(isPresented: $showingFilters) {
            FeedFilterSheet(viewModel: viewModel)
                .presentationDetents([.medium, .large])
        }
        .navigationDestination(isPresented: $showingRandom) {
            if let media = randomMedia {
            MediaDetailView(mediaId: media.id)
        }
        }
        .refreshable {
            railsReloadKey += 1
            await viewModel.loadInitial()
        }
        .task {
            if viewModel.items.isEmpty {
                // Only on the genuinely first load -- applying the saved
                // default_sort preference here (not in FeedViewModel's own
                // init, which runs before session.currentUser is
                // necessarily populated) instead of every time this view
                // reappears, so it never clobbers a sort the viewer already
                // picked for this session from the filter shelf.
                if let defaultSort = settings?.defaultSort, !defaultSort.isEmpty {
                    viewModel.sort = defaultSort
                }
                await viewModel.loadInitial()
                }
                }
            }

    private var isFiltering: Bool {
        !viewModel.query.isEmpty || viewModel.categoryId != nil || viewModel.subcategoryId != nil || viewModel.mediaKind != nil
    }

    // MARK: Header

    private var header: some View {
        NyxMasthead(kicker: "The archive · \(Nyx.dateline())", title: "Browse", subtitle: "Everything on the wall, \(currentSort.label.lowercased()) first.")
    }

    // MARK: Search

    private var searchCapsule: some View {
        HStack(spacing: 10) {
            // One door into the unified Search (posts and people at once)
            // rather than a feed-only text field beside a separate people
            // search -- see SearchView's header comment for why that split
            // was removed. Feed-only keyword filtering still lives in the
            // filter sheet, which also saves it as an alert.
            NavigationLink {
                SearchView()
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: "magnifyingglass")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(Color.accentColor)
                        .nyxGlow(.accentColor, radius: 6)
                    Text("Search posts, tags, people")
                        .font(.system(size: 15, design: .serif))
                        .italic()
                        .foregroundStyle(Nyx.mist)
                    Spacer()
                }
                .padding(.horizontal, 18)
                .frame(height: 50)
                .nyxGlass(radius: 25)
            }
            .buttonStyle(NyxPressStyle(scale: 0.98))

            Button {
                showingFilters = true
            } label: {
                NyxOrb(systemImage: "slider.horizontal.3", size: 50, active: isFiltering)
                    .overlay(alignment: .topTrailing) {
                        if isFiltering {
                            Circle().fill(Nyx.ember).frame(width: 9, height: 9).nyxGlow(Nyx.ember, radius: 5).offset(x: -4, y: 4)
                        }
                    }
            }
            .buttonStyle(NyxPressStyle())
            .accessibilityLabel("Filters")

            Button {
                openRandom()
            } label: {
                Group {
                    if isPickingRandom {
                        ProgressView().frame(width: 50, height: 50).nyxGlass(radius: 25)
                    } else {
                        NyxOrb(systemImage: "sparkles", size: 50)
                    }
                }
            }
            .buttonStyle(NyxPressStyle())
            .disabled(isPickingRandom)
            .accessibilityLabel("Surprise me")
        }
        .padding(.horizontal, 20)
    }

    /// "Surprise me" -- asks the backend for one random visible post
    /// (`GET /api/media/random`) rather than picking from whatever page of
    /// the feed happens to be loaded on-device, so every category/tag on
    /// the site is reachable from this button, not just what's scrolled
    /// into view so far.
    private func openRandom() {
        guard !isPickingRandom else { return }
        isPickingRandom = true
        Task {
            defer { isPickingRandom = false }
            do {
                randomMedia = try await GalleryAPIClient.shared.randomMedia()
                showingRandom = true
            } catch {
                if !error.isCancellation { viewModel.errorMessage = error.localizedDescription }
            }
        }
    }

    // MARK: Filter shelf

    private static let sortOptions: [(value: String, label: String, icon: String)] = [
        ("new", "Newest", "sparkles"),
        ("popular", "Popular", "heart.fill"),
        ("views", "Most viewed", "eye.fill"),
        ("downloads", "Downloaded", "arrow.down.circle.fill"),
        ("old", "Oldest", "hourglass"),
    ]

    private var currentSort: (value: String, label: String, icon: String) {
        Self.sortOptions.first { $0.value == viewModel.sort } ?? Self.sortOptions[0]
    }

    private var filterShelf: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                Menu {
                    Picker("Sort", selection: Binding(
                        get: { viewModel.sort },
                        set: { newValue in
                            guard newValue != viewModel.sort else { return }
                            viewModel.sort = newValue
                            Task { await viewModel.loadInitial() }
                        }
                    )) {
                        ForEach(Self.sortOptions, id: \.value) { option in
                            Label(option.label, systemImage: option.icon).tag(option.value)
                        }
                    }
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: currentSort.icon).imageScale(.small)
                        Text(currentSort.label.uppercased())
                        Image(systemName: "chevron.down").font(.system(size: 9, weight: .bold))
                    }
                    .font(Nyx.mono(11, weight: .bold))
                    .padding(.horizontal, 14)
                    .padding(.vertical, 9)
                    .background(Capsule().fill(Color.accentColor.opacity(0.16)))
                    .overlay(Capsule().strokeBorder(Color.accentColor.opacity(0.6)))
                    .foregroundStyle(Color.accentColor)
                }
                .accessibilityLabel("Sort: \(currentSort.label)")

                Rectangle()
                    .fill(Nyx.hairline)
                    .frame(width: 1, height: 22)

                if !viewModel.query.isEmpty {
                    NyxChip(title: "“\(viewModel.query)”", systemImage: "xmark", isSelected: true) {
                        viewModel.query = ""
                        Task { await viewModel.loadInitial() }
                    }
                    .accessibilityLabel("Clear search \(viewModel.query)")
                }

                CategoryChipsRow(selectedCategoryId: $viewModel.categoryId) { categoryId in
                    viewModel.categoryId = categoryId
                    viewModel.subcategoryId = nil
                    Task { await viewModel.loadInitial() }
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 10)
        }
        .background(Nyx.skyTop.opacity(0.75).background(.ultraThinMaterial))
        .overlay(alignment: .bottom) {
            Rectangle().fill(Nyx.hairline).frame(height: 1)
        }
    }

    // MARK: Results

    @ViewBuilder
    private var resultsSection: some View {
        VStack(alignment: .leading, spacing: 14) {
            NyxIndexHeader(
                index: 1,
                kicker: isFiltering ? "Filtered" : "The wall",
                title: isFiltering ? "Results" : "Fresh tonight"
            )
            .padding(.top, 12)

            if let errorMessage = viewModel.errorMessage {
                InlineErrorView(message: errorMessage) { await viewModel.loadInitial() }
            }

            if viewModel.isLoading && viewModel.items.isEmpty {
                SkeletonGridView(lanes: lanes)
            } else if viewModel.items.isEmpty {
                ContentUnavailableCompat(
                    title: "Nothing here",
                    systemImage: "sparkle.magnifyingglass",
                    hint: isFiltering ? "Try another category, or clear the filters." : nil
                )
                .frame(maxWidth: .infinity)
                .padding(.top, 40)
            } else {
                NyxMediaGrid(items: viewModel.items) { item in
                    await viewModel.loadMoreIfNeeded(currentItem: item)
                }

                if viewModel.isLoadingMore {
                    ProgressView().frame(maxWidth: .infinity).padding()
                } else if !viewModel.items.isEmpty {
                    NyxRule(label: "\(viewModel.items.count) works").padding(.horizontal, 20).padding(.top, 8)
                }
            }
        }
    }

    private var lanes: Int {
        GridRhythm.lanes(density: settings?.gridDensity, regularWidth: horizontalSizeClass == .regular)
    }
}

