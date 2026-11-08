import SwiftUI

/// Studio, as on the website: dashboard on top, then every post you've
/// uploaded as a list with status pills, filters, per-post actions and
/// bulk actions in selection mode.
struct StudioView: View {
    @StateObject private var viewModel = StudioViewModel()
    @State private var filter: StudioFilter = .all
    @State private var query = ""
    @State private var showingBulkDeleteConfirm = false
    @State private var showingBulkTagPrompt = false
    @State private var bulkTagInput = ""
    @State private var downloadURL: URL?
    @State private var showingDownloadShare = false
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var quickActionRouter: QuickActionRouter

    private var filteredItems: [MediaItem] {
        let base: [MediaItem]
        switch filter {
        case .all:
            base = viewModel.items.filter { $0.deletedAt == nil }
        case .deleted:
            base = viewModel.items.filter { $0.deletedAt != nil }
        case .scheduled:
            base = viewModel.items.filter { item in
                guard item.deletedAt == nil, let publishAt = DateFormatting.parse(item.publishAt) else { return false }
                return publishAt > Date()
            }
        case .public, .unlisted, .private:
            base = viewModel.items.filter { $0.deletedAt == nil && ($0.visibility ?? "public") == filter.rawValue }
        }
        let q = query.trimmingCharacters(in: .whitespaces).lowercased()
        guard !q.isEmpty else { return base }
        return base.filter { item in
            (item.title ?? "").lowercased().contains(q) || (item.tags ?? []).contains { $0.lowercased().contains(q) }
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                NyxMasthead(kicker: "Studio · \(Nyx.dateline())", title: "The studio", subtitle: "How your posts are doing, and everything you've uploaded.", size: 40)
                    .padding(.horizontal, -16)
                HStack(spacing: 8) {
                    if let me = session.currentUser {
                        NavigationLink { ProfileView(username: me.username) } label: { Label("View channel", systemImage: "eye") }
                            .buttonStyle(CinemaPillStyle())
                    }
                    Button { quickActionRouter.pendingDestination = .upload } label: { Label("Upload", systemImage: "arrow.up") }
                        .buttonStyle(CinemaPillStyle(prominent: true))
                }

                StudioAnalyticsSection(postCount: viewModel.items.filter { $0.deletedAt == nil }.count)

                NyxIndexHeader(index: 2, kicker: "\(filteredItems.count) works", title: "Content")
                    .padding(.horizontal, -16)
                    .padding(.top, 10)
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").foregroundStyle(Nyx.dim)
                    TextField("Filter by title or tag", text: $query)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
                .nyxGlass(radius: 24)
                StudioFilterChipsRow(selected: $filter)

                if let errorMessage = viewModel.errorMessage {
                    Text(errorMessage).font(.footnote).foregroundStyle(Nyx.ember)
                }

                LazyVStack(spacing: 0) {
                    ForEach(filteredItems) { item in
                        StudioRow(item: item, viewModel: viewModel)
                        Rectangle().fill(Nyx.hairline).frame(height: 1)
                    }
                }
                .nyxGlass(radius: Nyx.Radius.panel)
                .opacity(filteredItems.isEmpty ? 0 : 1)
            }
            .padding(16)
            .padding(.bottom, 20)
        }
        .nyxScreen()
        .navigationTitle("")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button(viewModel.isSelecting ? "Done" : "Select") { viewModel.toggleSelectionMode() }
            }
        }
        .overlay {
            if viewModel.isLoading && viewModel.items.isEmpty {
                ProgressView()
            } else if viewModel.items.isEmpty && !viewModel.isLoading {
                ContentUnavailableCompat(title: "No uploads yet", systemImage: "film", hint: "Posts you publish show up here, with their stats and controls.") {
                    Button("Upload your first post") { quickActionRouter.pendingDestination = .upload }
                        .buttonStyle(CinemaPillStyle(prominent: true))
                }
            }
        }
        .safeAreaInset(edge: .bottom) {
            if viewModel.isSelecting && !viewModel.selectedIds.isEmpty { bulkActionBar }
        }
        .sheet(isPresented: $showingDownloadShare) {
            if let downloadURL { ShareSheet(activityItems: [downloadURL]) }
        }
        .refreshable { await viewModel.load() }
        .task { await viewModel.load() }
        .confirmationDialog(
            "Delete \(viewModel.selectedIds.count) post\(viewModel.selectedIds.count == 1 ? "" : "s")?",
            isPresented: $showingBulkDeleteConfirm,
            titleVisibility: .visible
        ) {
            Button("Delete", role: .destructive) { Task { await viewModel.bulkDelete() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("You can restore deleted posts later from the Deleted filter.")
        }
        .alert("Add a tag to \(viewModel.selectedIds.count) post\(viewModel.selectedIds.count == 1 ? "" : "s")", isPresented: $showingBulkTagPrompt) {
            TextField("Tag", text: $bulkTagInput)
            Button("Add") {
                Task { await viewModel.bulkAddTag(bulkTagInput) }
                bulkTagInput = ""
            }
            Button("Cancel", role: .cancel) { bulkTagInput = "" }
        }
    }

    private var bulkActionBar: some View {
        HStack(spacing: 14) {
            Text("\(viewModel.selectedIds.count) SELECTED").font(Nyx.mono(11, weight: .bold)).foregroundStyle(Nyx.ink)
            Spacer()
            Menu {
                Button("Public") { Task { await viewModel.bulkSetVisibility("public") } }
                Button("Unlisted") { Task { await viewModel.bulkSetVisibility("unlisted") } }
                Button("Private") { Task { await viewModel.bulkSetVisibility("private") } }
            } label: { Image(systemName: "eye") }
                .accessibilityLabel("Set visibility")
            Button { showingBulkTagPrompt = true } label: { Image(systemName: "tag") }
                .accessibilityLabel("Add tag")
            Button {
                Task {
                    if let url = await viewModel.downloadSelected() {
                        downloadURL = url
                        showingDownloadShare = true
                    }
                }
            } label: {
                if viewModel.isDownloading { ProgressView() } else { Image(systemName: "arrow.down.circle") }
            }
            .accessibilityLabel("Download")
            Button(role: .destructive) {
                Haptics.warning()
                showingBulkDeleteConfirm = true
            } label: { Image(systemName: "trash") }
                .accessibilityLabel("Delete")
        }
        .font(.system(size: 17, weight: .semibold))
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(Capsule().fill(Nyx.skyTop.opacity(0.85)).background(.ultraThinMaterial, in: Capsule()))
        .overlay(Capsule().strokeBorder(Color.accentColor.opacity(0.6)))
        .nyxGlow(.accentColor, radius: 14)
        .padding(.horizontal)
        .padding(.bottom, 8)
        .disabled(viewModel.isBulkWorking)
    }
}

/// One post in the content list.
private struct StudioRow: View {
    let item: MediaItem
    @ObservedObject var viewModel: StudioViewModel

    private var selected: Bool { viewModel.selectedIds.contains(item.id) }
    private var deleted: Bool { item.deletedAt != nil }
    private var scheduled: Bool {
        guard let p = DateFormatting.parse(item.publishAt) else { return false }
        return p > Date()
    }

    var body: some View {
        Group {
            if viewModel.isSelecting {
                Button { viewModel.toggleSelected(item) } label: { content }.buttonStyle(.plain)
            } else if deleted {
                content
            } else {
                NavigationLink { MediaDetailView(mediaId: item.id) } label: { content }.buttonStyle(.plain)
            }
        }
        .contextMenu { actions }
    }

    private var content: some View {
        HStack(spacing: 12) {
            if viewModel.isSelecting {
                Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                    .font(.title3)
                    .foregroundStyle(selected ? Color.accentColor : Nyx.dim)
            }
            CinemaPosterImage(item: item)
                .frame(width: 104, height: 58)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Nyx.hairline))
                .opacity(deleted ? 0.5 : 1)
            VStack(alignment: .leading, spacing: 5) {
                Text(item.title?.nilIfEmpty ?? "Untitled").font(.system(size: 15, weight: .semibold, design: .serif)).foregroundStyle(Nyx.ink).lineLimit(1)
                HStack(spacing: 4) {
                    if deleted {
                        pill("Deleted", Nyx.ember)
                    } else {
                        pill((item.visibility ?? "public").capitalized, color(for: item.visibility))
                        if scheduled { pill("Scheduled", Color(red: 1, green: 0.72, blue: 0.3)) }
                        if item.pinnedAt != nil { pill("Pinned", Nyx.mist) }
                        if item.isAdult == true { pill("18+", Nyx.ember) }
                    }
                }
                Text("\(CinemaFormat.compact(item.views ?? 0)) VIEWS · \(item.likeCount ?? 0) LIKES · \(DateFormatting.relative(item.createdAt).uppercased())")
                    .font(Nyx.mono(9))
                    .foregroundStyle(Nyx.dim)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
            if !viewModel.isSelecting {
                Menu { actions } label: {
                    Image(systemName: "ellipsis").frame(width: 30, height: 30).foregroundStyle(Nyx.mist)
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private var actions: some View {
        if deleted {
            Button { Task { await viewModel.restore(item) } } label: { Label("Restore", systemImage: "arrow.uturn.backward") }
        } else {
            Menu("Visibility") {
                Button("Public") { Task { await viewModel.updateVisibility(item, visibility: "public") } }
                Button("Unlisted") { Task { await viewModel.updateVisibility(item, visibility: "unlisted") } }
                Button("Private") { Task { await viewModel.updateVisibility(item, visibility: "private") } }
            }
            Button { Task { await viewModel.togglePinned(item) } } label: {
                Label(item.pinnedAt == nil ? "Pin to channel" : "Unpin", systemImage: "pin")
            }
            Button(role: .destructive) { Task { await viewModel.delete(item) } } label: { Label("Delete", systemImage: "trash") }
        }
    }

    private func pill(_ text: String, _ color: Color) -> some View {
        Text(text.uppercased())
            .font(Nyx.mono(9, weight: .bold))
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .overlay(Capsule().strokeBorder(color.opacity(0.5)))
            .foregroundStyle(color)
    }

    private func color(for visibility: String?) -> Color {
        switch visibility {
        case "unlisted": return Color(red: 1, green: 0.72, blue: 0.3)
        case "private": return Nyx.violet
        default: return Nyx.cyan
        }
    }
}
