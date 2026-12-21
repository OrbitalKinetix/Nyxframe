import SwiftUI

/// Browse, redesigned as the Atlas (2026-12-08): a category rail on the
/// left (A to Z with a "jump to letter" menu, or biggest first) whose categories open
/// into their subcategories, and the chosen place on the right -- its
/// subcategories as cover tiles, then everything in it. One compact filter
/// bar replaces the rows of pills. Requests, ordering and wording come from
/// the Rust core (`tv_browse.rs`); this view only lays them out.
struct DiscoverScreen: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var navigator: TVNavigator
    @StateObject private var model = AtlasModel()
    /// Remembered on this TV, like the web app keeps it for the session.
    @AppStorage("nyxframe_tv_adult_filter") private var adultMode = "show"
    @AppStorage("nyxframe_tv_atlas_order") private var orderRaw = "az"

    private var order: AtlasOrder { orderRaw == "big" ? .popular : .alphabetical }

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            rail
                .frame(width: 520)
                .clipped()
                // Marks the clip for the simulator's overlap check (UI tests see unclipped frames).
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("nyx.clipped")
                .background(TVTheme.panel.opacity(0.55))
            ScrollView {
                VStack(alignment: .leading, spacing: 40) {
                    header
                    if let cat = model.category, model.subcategoryId == nil, !cat.subcategories.isEmpty {
                        subcategoryTiles(cat)
                    }
                    results
                }
                .padding(.horizontal, 60)
                .padding(.vertical, 40)
            }
            .background(alignment: .top) { backdrop }
        }
        .tvScreenBackground()
        .task {
            guard !model.started else { return }
            model.filter.adult = adultMode
            if let sort = session.currentUser?.userSettings?.defaultSort, !sort.isEmpty { model.filter.sort = sort }
            await model.start()
        }
    }

    // MARK: Rail

    /// The letter picked from "Jump to"; the rail scrolls there.
    @State private var jump: String?

    private var rail: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Browse").font(.system(size: 48, weight: .heavy))
                TVNowPlayingBadge()
            }
            HStack(spacing: 12) {
                TVPill(title: "A–Z", isSelected: order == .alphabetical) { orderRaw = "az" }
                TVPill(title: "Biggest", isSelected: order == .popular) { orderRaw = "big" }
                if order == .alphabetical, sections.count > 1 {
                    // One button instead of a row of 27 letters (which ran
                    // out of the rail and over the filters on a real TV).
                    Menu {
                        ForEach(sections, id: \.title) { s in Button(s.title) { jump = s.title } }
                    } label: {
                        Image(systemName: "textformat.abc").accessibilityLabel("Jump to a letter")
                    }
                    .menuStyle(.button)
                    .buttonStyle(TVPrismChipStyle())
                }
            }
            .fixedSize()
            .focusSection()
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 4) {
                        railRow(title: "Everything", count: nil, symbol: "sparkles", selected: model.filter.categoryId == nil) {
                            model.choose(category: nil, subcategory: nil)
                        }
                        ForEach(sections, id: \.title) { section in
                            Text(section.title)
                                .font(TVTheme.kicker)
                                .foregroundStyle(TVTheme.ember.opacity(0.8))
                                .padding(.top, 16)
                                .padding(.leading, 4)
                                .id("sec-\(section.title)")
                            ForEach(section.categories, id: \.id) { cat in
                                railRow(title: cat.name, count: cat.count, symbol: cat.subcategories.isEmpty ? nil : (model.filter.categoryId == cat.id ? "chevron.down" : "chevron.right"), selected: model.filter.categoryId == cat.id && model.subcategoryId == nil) {
                                    model.choose(category: cat, subcategory: nil)
                                }
                                if model.filter.categoryId == cat.id {
                                    ForEach(cat.subcategories, id: \.id) { sub in
                                        railRow(title: sub.name, count: sub.count, symbol: nil, selected: model.subcategoryId == sub.id, indent: true) {
                                            model.choose(category: cat, subcategory: sub)
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Room for the focus lift, inside the rail's own edges.
                    .padding(.horizontal, 18)
                    .padding(.vertical, 12)
                }
                .onChange(of: jump) { _, letter in
                    guard let letter else { return }
                    withAnimation { proxy.scrollTo("sec-\(letter)", anchor: .top) }
                    jump = nil
                }
            }
            .focusSection()
        }
        .padding(.leading, 40)
        .padding(.trailing, 18)
        .padding(.top, 40)
    }

    private var sections: [AtlasSection] { atlasSections(categories: model.categories, order: order) }

    private func railRow(title: String, count: Int64?, symbol: String?, selected: Bool, indent: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                if indent { Capsule().fill(TVTheme.violet.opacity(0.7)).frame(width: 4, height: 30) }
                Text(title)
                    .font(indent ? .callout : .headline)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let count {
                    Text(count.compactString)
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                        .fixedSize()
                }
                if let symbol {
                    Image(systemName: symbol).font(.caption.weight(.bold)).foregroundStyle(.secondary).frame(width: 24)
                }
            }
            .padding(.leading, indent ? 20 : 0)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .foregroundStyle(selected ? TVTheme.ember : .primary)
            .background(selected ? TVTheme.ember.opacity(0.14) : .clear, in: RoundedRectangle(cornerRadius: 12))
        }
        .buttonStyle(.plain)
    }

    // MARK: Header + filters

    private var header: some View {
        VStack(alignment: .leading, spacing: 14) {
            if model.category != nil {
                Text(breadcrumb.uppercased()).font(TVTheme.kicker).tracking(3).foregroundStyle(TVTheme.cyan).lineLimit(1)
            }
            HStack(alignment: .center, spacing: 24) {
                Text(browseHeading(filter: model.filter, category: model.category?.name, subcategory: model.subcategory?.name))
                    .font(.system(size: 52, weight: .bold))
                    .lineLimit(1)
                    .minimumScaleFactor(0.6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                tools.fixedSize()
            }
            // The filters scroll sideways if they ever need more room than
            // the screen has, instead of squeezing their words letter by letter.
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 16) {
                    filterMenu("Type", value: kindLabel, symbol: "square.grid.2x2") {
                        Picker("Show", selection: kindBinding) {
                            Text("Everything").tag("all")
                            Text("Videos").tag("video")
                            Text("Images").tag("image")
                        }
                    }
                    filterMenu("Length", value: lengthLabel(length: model.filter.length), symbol: "timer") {
                        ForEach(browseLengths(), id: \.self) { l in
                            Button { model.update { $0.length = l } } label: {
                                if model.filter.length == l { Label(lengthLabel(length: l), systemImage: "checkmark") } else { Text(lengthLabel(length: l)) }
                            }
                        }
                    }
                    filterMenu("Sort", value: browseSorts().first { $0.key == model.filter.sort }?.label ?? "Newest", symbol: "arrow.up.arrow.down") {
                        ForEach(browseSorts(), id: \.key) { s in
                            Button { model.update { $0.sort = s.key } } label: {
                                if model.filter.sort == s.key { Label(s.label, systemImage: "checkmark") } else { Text(s.label) }
                            }
                        }
                    }
                    filterMenu("18+", value: adultLabel(mode: model.filter.adult), symbol: "eye") {
                        ForEach(["show", "hide", "only"], id: \.self) { mode in
                            Button {
                                adultMode = mode
                                model.update { $0.adult = mode }
                            } label: {
                                if model.filter.adult == mode { Label(adultLabel(mode: mode), systemImage: "checkmark") } else { Text(adultLabel(mode: mode)) }
                            }
                        }
                    }
                    if session.currentUser != nil {
                        Button { model.update { $0.hideWatched.toggle() } } label: {
                            chip("Watched", value: model.filter.hideWatched ? "Hidden" : "Shown", symbol: model.filter.hideWatched ? "eye.slash" : "checkmark.circle")
                        }
                        // Without the Prism style tvOS drew this as a blank green pill.
                        .buttonStyle(TVPrismChipStyle())
                    }
                }
                .padding(.vertical, 18)
                .padding(.horizontal, 12)
            }
            .padding(.horizontal, -12)
            // Scrolled sideways, the chips slid under the category rail; keep them in their lane
            // (the inner padding leaves room for the focus lift).
            .clipped()
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("nyx.clipped")
            .focusSection()
            if model.filter.adult == "only", session.currentUser?.ageVerifiedAt == nil {
                Label(session.currentUser == nil
                      ? "18+ posts stay locked until you sign in with an age-verified account."
                      : "18+ posts stay locked until your age is verified on the Nyxframe website.",
                      systemImage: "lock")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    /// Surprise me, slideshow and Night Gallery, beside the title.
    private var tools: some View {
        HStack(spacing: 14) {
            Button {
                if let pick = model.items.filter({ $0.locked != true }).randomElement() { navigator.openMedia(pick, in: model.items) }
            } label: { Image(systemName: "sparkles").accessibilityLabel("Surprise me") }
            .disabled(model.items.isEmpty)
            NavigationLink(value: TVRoute.slideshow(items: model.items.filter { !$0.isVideo && $0.locked != true })) {
                Image(systemName: "play.rectangle.on.rectangle").accessibilityLabel("Slideshow")
            }
            .disabled(model.items.allSatisfy { $0.isVideo || $0.locked == true })
            NavigationLink(value: TVRoute.nightGallery(query: "")) { Image(systemName: "moon.stars").accessibilityLabel("Night Gallery") }
        }
        .tvChip()
        .focusSection()
    }

    private func filterMenu<Content: View>(_ title: String, value: String, symbol: String, @ViewBuilder content: () -> Content) -> some View {
        Menu { content() } label: { chip(title, value: value, symbol: symbol) }
            .menuStyle(.button)
            .buttonStyle(TVPrismChipStyle())
    }

    /// A filter's name over its current value, never wrapped.
    private func chip(_ title: String, value: String, symbol: String) -> some View {
        HStack(spacing: 12) {
            Image(systemName: symbol).font(.callout)
            VStack(alignment: .leading, spacing: 0) {
                Text(title.uppercased()).font(.caption2.weight(.heavy)).tracking(2).foregroundStyle(.secondary)
                Text(value).font(.callout.weight(.semibold))
            }
        }
        .lineLimit(1)
        .fixedSize()
    }

    private var breadcrumb: String {
        var parts = ["Atlas"]
        if let c = model.category { parts.append(c.name) }
        if let s = model.subcategory { parts.append(s.name) }
        let count = model.subcategory?.count ?? model.category?.count
        return parts.joined(separator: " › ") + (count.map { " · \($0.compactString) posts" } ?? "")
    }

    private var kindLabel: String {
        switch model.filter.kind { case "video": return "Videos"; case "image": return "Images"; default: return "Everything" }
    }

    private var kindBinding: Binding<String> {
        Binding(get: { model.filter.kind ?? "all" }, set: { v in model.update { $0.kind = v == "all" ? nil : v } })
    }

    /// The chosen place's cover, softly lit behind the header.
    @ViewBuilder
    private var backdrop: some View {
        if let url = (model.subcategory?.coverUrl ?? model.category?.coverUrl).flatMap(URL.init(string:)) {
            CachedAsyncImage(url: url) { phase in
                if case .success(let image) = phase { image.resizable().scaledToFill() } else { Color.clear }
            }
            .frame(height: 520)
            .clipped()
            .opacity(0.28)
            .mask(LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom))
            .allowsHitTesting(false)
            .id(url)
            .transition(.opacity)
        }
    }

    // MARK: Subcategories

    private func subcategoryTiles(_ cat: AtlasCategory) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            TVSectionHeader(title: "Inside \(cat.name)")
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: 36) {
                    ForEach(cat.subcategories, id: \.id) { sub in
                        Button { model.choose(category: cat, subcategory: sub) } label: {
                            ZStack(alignment: .bottomLeading) {
                                CachedAsyncImage(url: sub.coverUrl.flatMap(URL.init(string:))) { phase in
                                    if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                                }
                                .frame(width: 330, height: 186)
                                .clipped()
                                LinearGradient(colors: [.clear, .black.opacity(0.85)], startPoint: .center, endPoint: .bottom)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(sub.name).font(.headline).lineLimit(1)
                                    Text("\(sub.count.compactString) posts").font(.caption2).foregroundStyle(.secondary)
                                }
                                .padding(14)
                            }
                            .frame(width: 330, height: 186)
                        }
                        .buttonStyle(TVPrismCardStyle())
                    }
                }
                .padding(.vertical, 24)
                .padding(.horizontal, 24)
            }
            // Clipped to the content side so the row never slides over the rail.
            .padding(.horizontal, -24)
        }
        .focusSection()
    }

    // MARK: Results

    private let columns = Array(repeating: GridItem(.flexible(), spacing: 40, alignment: .top), count: 3)

    @ViewBuilder
    private var results: some View {
        if model.isLoading && model.items.isEmpty {
            TVLoadingView(label: "Charting the gallery…")
        } else if let error = model.errorMessage, model.items.isEmpty {
            TVMessageView(systemImage: "wifi.exclamationmark", title: "Couldn't load posts", message: error) { Task { await model.reload() } }
        } else if model.items.isEmpty {
            TVMessageView(systemImage: "sparkles", title: "Nothing here yet", message: "Try another place on the rail, or loosen the filters.")
        } else {
            LazyVGrid(columns: columns, alignment: .leading, spacing: 40) {
                ForEach(model.items) { item in
                    TVMediaCard(item: item) { navigator.openMedia(item, in: model.items) }
                        .onAppear { Task { await model.loadMore(after: item) } }
                }
            }
            .focusSection()
            if model.isLoadingMore { ProgressView().frame(maxWidth: .infinity) }
        }
    }
}

/// Atlas state: the tree, the filter and the result pages (fetched by the core).
@MainActor
final class AtlasModel: ObservableObject {
    @Published var categories: [AtlasCategory] = []
    @Published var filter = BrowseFilter(categoryId: nil, subcategoryId: nil, kind: nil, length: .any, adult: "show", sort: "new", hideWatched: false)
    @Published var items: [MediaItem] = []
    @Published var isLoading = false
    @Published var isLoadingMore = false
    @Published var errorMessage: String?
    private(set) var started = false
    private var reachedEnd = false
    private var generation = 0
    private let pageSize: UInt32 = 48

    var category: AtlasCategory? { filter.categoryId.flatMap { id in categories.first { $0.id == id } } }
    var subcategoryId: Int64? { filter.subcategoryId }
    var subcategory: AtlasSubcategory? { filter.subcategoryId.flatMap { id in category?.subcategories.first { $0.id == id } } }

    func start() async {
        started = true
        async let tree = try? NyxCoreBridge.shared.tvAtlas()
        await reload()
        categories = await tree ?? []
    }

    func choose(category: AtlasCategory?, subcategory: AtlasSubcategory?) {
        update {
            $0.categoryId = category?.id
            $0.subcategoryId = subcategory?.id
        }
    }

    func update(_ change: (inout BrowseFilter) -> Void) {
        var f = filter
        change(&f)
        guard f != filter else { return }
        filter = f
        Task { await reload() }
    }

    func reload() async {
        generation += 1
        let gen = generation
        isLoading = true
        errorMessage = nil
        reachedEnd = false
        defer { if gen == generation { isLoading = false } }
        do {
            let page = TVDecode.media(try await NyxCoreBridge.shared.tvBrowsePage(filter: filter, offset: 0, limit: pageSize))
            guard gen == generation else { return }
            items = page
            reachedEnd = page.count < Int(pageSize)
        } catch {
            guard gen == generation else { return }
            errorMessage = error.coreMessage
            items = []
        }
    }

    func loadMore(after item: MediaItem) async {
        guard !reachedEnd, !isLoadingMore, !isLoading, items.suffix(6).contains(where: { $0.id == item.id }) else { return }
        let gen = generation
        isLoadingMore = true
        defer { isLoadingMore = false }
        guard let bytes = try? await NyxCoreBridge.shared.tvBrowsePage(filter: filter, offset: UInt32(items.count), limit: pageSize), gen == generation else { return }
        let page = TVDecode.media(bytes)
        let known = Set(items.map(\.id))
        items.append(contentsOf: page.filter { !known.contains($0.id) })
        reachedEnd = page.count < Int(pageSize)
    }
}

/// The server's `{media: [...]}` answers (passed through by the core) as posts.
enum TVDecode {
    static func media(_ bytes: Data) -> [MediaItem] {
        (try? TVHomeBundle.decoder.decode(MediaListResponse.self, from: bytes))?.media ?? []
    }

    static func collections(_ bytes: Data) -> [CollectionSummary] {
        (try? TVHomeBundle.decoder.decode(CollectionsResponse.self, from: bytes))?.collections ?? []
    }
}
