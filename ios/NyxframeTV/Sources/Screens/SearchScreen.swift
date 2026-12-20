import SwiftUI

/// Searches posts and people at once, using tvOS's native search keyboard
/// (which also accepts Siri dictation and the iPhone keyboard).
struct SearchScreen: View {
    /// A search link's text (`nyxframe://search?q=…`).
    var initialQuery = ""
    @EnvironmentObject private var navigator: TVNavigator
    @State private var query = ""
    @State private var posts: [MediaItem] = []
    @State private var people: [GalleryUser] = []
    /// Search by meaning (CLIP on the server): pictures and videos that
    /// look like the words, even when no title or tag says them.
    @State private var meaning: [FeedItem] = []
    @State private var tags: [String] = []
    @State private var isSearching = false
    @State private var searchedFor = ""

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 44) {
                if query.trimmingCharacters(in: .whitespaces).isEmpty {
                    suggestions
                } else if isSearching && posts.isEmpty && people.isEmpty && meaning.isEmpty {
                    TVLoadingView(label: "Searching…")
                } else if posts.isEmpty && people.isEmpty && meaning.isEmpty && searchedFor == query {
                    TVMessageView(systemImage: "magnifyingglass", title: "No results for “\(query)”", message: "Try a tag, a title, or a creator's name.")
                } else {
                    if !people.isEmpty {
                        VStack(alignment: .leading, spacing: 20) {
                            Text("People").font(.title3.bold())
                            ScrollView(.horizontal, showsIndicators: false) {
                                LazyHStack(spacing: 32) {
                                    ForEach(people) { user in
                                        Button {
                                            navigator.push(.user(user.username))
                                        } label: {
                                            VStack(spacing: 12) {
                                                TVRingAvatar(url: user.avatarUrl, name: user.displayName ?? user.username, size: 130, fill: 0.7)
                                                Text(user.displayName ?? user.username).font(.callout.bold()).lineLimit(1)
                                                Text("@\(user.username)").font(.caption2).foregroundStyle(.secondary)
                                            }
                                            .frame(width: 220)
                                            .padding(.vertical, 16)
                                        }
                                        .buttonStyle(TVPrismCardStyle())
                                    }
                                }
                                .padding(.vertical, 24)
                            }
                            .scrollClipDisabled()
                        }
                        .focusSection()
                    }
                    if !posts.isEmpty {
                        VStack(alignment: .leading, spacing: 20) {
                            TVSectionHeader(index: people.isEmpty ? 1 : 2, title: "Posts")
                            TVMediaGrid(items: posts) { item, all in navigator.openMedia(item, in: all) }
                        }
                    }
                    if !meaning.isEmpty {
                        VStack(alignment: .leading, spacing: 20) {
                            TVSectionHeader(title: "Looks like “\(searchedFor)”")
                            ScrollView(.horizontal, showsIndicators: false) {
                                LazyHStack(spacing: TVTheme.gridSpacing) {
                                    ForEach(meaning) { item in
                                        TVFeedCard(item: item) {
                                            navigator.push(.media(id: Int(item.id), siblings: meaning.map { Int($0.id) }))
                                        }
                                    }
                                }
                                .padding(.vertical, 30)
                            }
                            .scrollClipDisabled()
                        }
                        .focusSection()
                    }
                }
            }
            .padding(.horizontal, 80)
            .padding(.vertical, 40)
        }
        .tvScreenBackground()
        .searchable(text: $query, prompt: "Search wallpapers, memes, tags, people — or describe a picture")
        .searchSuggestions {
            // Popular tags that start with what's typed so far.
            let typed = query.trimmingCharacters(in: .whitespaces).lowercased()
            if typed.count >= 1 {
                ForEach(tags.filter { $0.lowercased().hasPrefix(typed) && $0.lowercased() != typed }.prefix(6), id: \.self) { tag in
                    Text("#\(tag)").searchCompletion(tag)
                }
            }
        }
        .task(id: query) { await search() }
        .task { await loadTags() }
        .onAppear { if query.isEmpty, !initialQuery.isEmpty { query = initialQuery } }
    }

    private var suggestions: some View {
        VStack(alignment: .leading, spacing: 24) {
            TVSectionHeader(title: "Popular tags")
            if tags.isEmpty {
                Text("Start typing to search the whole gallery.").foregroundStyle(.secondary)
            } else {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 260), spacing: 24)], alignment: .leading, spacing: 24) {
                    ForEach(tags, id: \.self) { tag in
                        Button("#\(tag)") { query = tag }.tvChip()
                    }
                }
                .focusSection()
            }
        }
    }

    private func search() async {
        let term = query.trimmingCharacters(in: .whitespaces)
        guard !term.isEmpty else {
            posts = []
            people = []
            meaning = []
            return
        }
        // Debounce: the keyboard updates the query on every letter.
        try? await Task.sleep(nanoseconds: 350_000_000)
        guard !Task.isCancelled else { return }
        isSearching = true
        defer { isSearching = false }
        async let postResults = GalleryAPIClient.shared.listMedia(query: term, sort: "popular", limit: 60)
        async let userResults = GalleryAPIClient.shared.searchUsers(query: term)
        async let meaningResults = NyxCoreBridge.shared.searchByMeaning(query: term, limit: 24)
        let foundPosts = (try? await postResults) ?? []
        let foundPeople = (try? await userResults) ?? []
        let seen = Set(foundPosts.map(\.id))
        let meaningList = await meaningResults
        let foundMeaning = meaningList.filter { !seen.contains(Int($0.id)) && !$0.locked }
        guard !Task.isCancelled else { return }
        posts = foundPosts
        people = foundPeople
        meaning = foundMeaning
        searchedFor = query
    }

    private func loadTags() async {
        guard tags.isEmpty else { return }
        tags = (try? await GalleryAPIClient.shared.popularTags()) ?? []
    }
}
