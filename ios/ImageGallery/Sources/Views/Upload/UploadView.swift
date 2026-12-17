import PhotosUI
import SwiftUI
import UIKit

struct UploadView: View {
    @StateObject private var viewModel = UploadViewModel()
    @State private var showingQueued = false
    @State private var showingPostPicker = false
    @State private var showingRecent = false
    @State private var queuedCount = 0
    /// "files" (this form) or "playlists" (PlaylistImportsView).
    @State private var mode = "files"

    // The backend (the server's max_tags_per_upload/max_tag_length,
    // defaults 12/32) silently truncates instead of rejecting an
    // over-the-limit submission — surface a heads-up client-side instead of
    // letting tags quietly disappear with no explanation.
    private var tagsWarning: String? {
        let parsed = viewModel.details.tags.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if parsed.count > 12 {
            return "Only the first 12 tags will be kept."
        }
        if parsed.contains(where: { $0.count > 32 }) {
            return "Tags longer than 32 characters will be truncated."
        }
        return nil
    }

    private var canSubmit: Bool {
        viewModel.hasFiles && viewModel.currentIsComplete && !viewModel.isLoadingFiles
    }

    /// The thumbnail binding for the on-screen file.
    private var thumbnailBinding: Binding<Data?> {
        Binding(get: { viewModel.currentFile?.customThumbnail }, set: { viewModel.setCustomThumbnail($0) })
    }

    var body: some View {
        if mode == "playlists" {
            PlaylistImportsView(mode: $mode, categoryNames: viewModel.categories.map(\.name))
                .navigationBarTitleDisplayMode(.inline)
                .task { if viewModel.categories.isEmpty { await viewModel.loadCategories() } }
        } else {
            filesScreen
        }
    }

    private var filesScreen: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                NyxMasthead(kicker: "Submission · \(Nyx.dateline())", title: viewModel.isBulk ? "\(viewModel.files.count) new works" : "New work", subtitle: "Hang something on the wall.", size: 40)
                    .padding(.horizontal, -16)
                NyxSegmented(selection: $mode, options: [("files", "Files"), ("playlists", "Playlists")])
                MediaPickerHeroCard(viewModel: viewModel)
                    .onChange(of: viewModel.pickerItems) { items in
                        guard !items.isEmpty else { return }
                        Task { await viewModel.handlePickerSelection() }
                    }

                if let errorMessage = viewModel.errorMessage {
                    Label(errorMessage, systemImage: "exclamationmark.triangle.fill")
                        .font(.footnote)
                        .foregroundStyle(Nyx.ember)
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Nyx.ember.opacity(0.12), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                }

                if let file = viewModel.currentFile {
                    Group {
                    HStack(spacing: 10) {
                        Button {
                            Task { await viewModel.analyze() }
                        } label: {
                            HStack {
                                if viewModel.isAnalyzing {
                                    ProgressView().tint(.white)
                                } else {
                                    Image(systemName: "wand.and.stars")
                                }
                                Text(viewModel.isAnalyzing ? "Analyzing…" : "Analyze")
                            }
                            .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(CinemaPillStyle(prominent: true))
                        .disabled(viewModel.isAnalyzing)
                        if viewModel.isBulk && viewModel.current > 0 {
                            Button { viewModel.reusePlacement() } label: {
                                Label("Same as previous", systemImage: "square.on.square")
                                    .frame(maxWidth: .infinity)
                            }
                            .buttonStyle(CinemaPillStyle())
                        }
                    }

                    UploadCardSection("Details", "text.alignleft") {
                        TextField("Title", text: $viewModel.details.title)
                            .onChange(of: viewModel.details.title) { newValue in
                                if newValue.count > 160 { viewModel.details.title = String(newValue.prefix(160)) }
                            }
                        Rectangle().fill(Nyx.hairline).frame(height: 1)
                        TextField("Description", text: $viewModel.details.description, axis: .vertical)
                            .lineLimit(3...8)
                            .onChange(of: viewModel.details.description) { newValue in
                                if newValue.count > 5000 { viewModel.details.description = String(newValue.prefix(5000)) }
                            }
                        Text("Lines starting with times (0:00 Intro, 1:24 Next part…) become chapters.")
                            .font(.caption)
                            .foregroundStyle(Nyx.mist)
                    }

                    UploadCardSection("Category", "square.grid.2x2") {
                        UploadCategoryChipsRow(categories: viewModel.categories, selectedName: $viewModel.details.categoryName)
                        TextField("Category", text: $viewModel.details.categoryName)
                            .onChange(of: viewModel.details.categoryName) { newValue in
                                if newValue.count > 80 { viewModel.details.categoryName = String(newValue.prefix(80)) }
                            }
                        Rectangle().fill(Nyx.hairline).frame(height: 1)
                        TextField("Subcategories (comma separated, up to \(formMaxSubcategories()))", text: $viewModel.details.subcategories)
                        if let subs = subcategorySuggestions, !subs.isEmpty {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 6) {
                                    ForEach(subs, id: \.self) { name in
                                        Button { addSubcategory(name) } label: {
                                            NyxTag(text: name)
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                            }
                        }
                    }

                    UploadCardSection("More categories", "square.grid.3x1.below.line.grid.1x2") {
                        ForEach(0..<extraSlotCount, id: \.self) { slot in
                            HStack {
                                TextField(slot == 0 ? "Also list in…" : "And in…", text: extraBinding(slot))
                                if !extraName(slot).isEmpty {
                                    Button { extraBinding(slot).wrappedValue = "" } label: { Image(systemName: "xmark.circle.fill") }
                                        .buttonStyle(.plain)
                                        .foregroundStyle(Nyx.mist)
                                }
                            }
                            if slot < extraSlotCount - 1 { Rectangle().fill(Nyx.hairline).frame(height: 1) }
                        }
                        let suggestions = activeExtraSlot.map { extraSuggestions(extraName($0)) } ?? []
                        if !suggestions.isEmpty {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 6) {
                                    ForEach(suggestions, id: \.self) { name in
                                        Button { pickExtra(name) } label: {
                                            NyxTag(text: name)
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                            }
                        }
                        if let problem = viewModel.placementError {
                            Label(problem, systemImage: "exclamationmark.triangle.fill").font(.footnote).foregroundStyle(Nyx.ember)
                        } else {
                            Text("Up to \(formMaxCategories()) categories in all, each name once.").font(.caption).foregroundStyle(Nyx.mist)
                        }
                    }

                    UploadCardSection("Tags", "tag") {
                        TagChipsField(tags: $viewModel.details.tags)
                        if let tagsWarning {
                            Text(tagsWarning).font(.footnote).foregroundStyle(Nyx.mist)
                        }
                        Button {
                            showingPostPicker = true
                        } label: {
                            Label("Reuse tags from one of your posts", systemImage: "tag.circle")
                                .font(Nyx.mono(11, weight: .semibold))
                                .foregroundStyle(Color.accentColor)
                        }
                        .buttonStyle(.borderless)
                    }

                    UploadCardSection("Source", "link") {
                        TextField("https://… (optional)", text: $viewModel.details.sourceURL)
                            .keyboardType(.URL)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                        Text("A YouTube link also brings in that video's comments, description and chapters.")
                            .font(.caption)
                            .foregroundStyle(Nyx.mist)
                    }

                    if file.isVideo {
                        ThumbnailPickerCard(thumbnail: thumbnailBinding, videoURL: file.fileURL)
                            .id(file.id)
                    }
                    }
                    Group {

                    UploadCardSection(viewModel.isBulk ? "This file" : "Settings", "slider.horizontal.3") {
                        Toggle("18+", isOn: $viewModel.details.isAdult)
                    }

                    if let file = viewModel.currentFile {
                        UploadCardSection("Edit", "crop.rotate") {
                            if file.isVideo {
                                HStack {
                                    TextField("Start (0:00)", text: optionalText(\.trimStart))
                                        .keyboardType(.numbersAndPunctuation)
                                    TextField("End", text: optionalText(\.trimEnd))
                                        .keyboardType(.numbersAndPunctuation)
                                }
                                .textFieldStyle(.roundedBorder)
                            }
                            Picker("Turn", selection: Binding(get: { viewModel.details.rotate ?? 0 }, set: { viewModel.details.rotate = $0 })) {
                                Text("None").tag(0)
                                Text("90° right").tag(90)
                                Text("180°").tag(180)
                                Text("90° left").tag(270)
                            }
                            .pickerStyle(.segmented)
                        }
                    }

                    if viewModel.isBulk {
                        Button {
                            viewModel.finishCurrent()
                        } label: {
                            Label(viewModel.filledCount + (viewModel.isFilled(viewModel.current) ? 0 : 1) >= viewModel.files.count ? "Done with this file" : "Done — next file", systemImage: "checkmark.circle")
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(CinemaPillStyle())
                        .disabled(!viewModel.currentIsComplete)
                    }

                    UploadCardSection(viewModel.isBulk ? "Visibility (all files)" : "Visibility", "eye") {
                        VisibilityCardPicker(visibility: $viewModel.visibility)
                    }

                    UploadCardSection(viewModel.isBulk ? "Settings (all files)" : "More settings", "gearshape") {
                        Toggle("Comments enabled", isOn: $viewModel.commentsEnabled)
                        Toggle("Downloads enabled", isOn: $viewModel.downloadsEnabled)
                        Toggle("AI metadata", isOn: $viewModel.autoAI)
                        Toggle("Keep camera info and location", isOn: $viewModel.keepMetadata)
                    }

                    if !viewModel.quotaLine.isEmpty {
                        Label(viewModel.quotaLine, systemImage: "internaldrive")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }

                    UploadCardSection("Schedule", "clock") {
                        Toggle("Schedule for later", isOn: $viewModel.scheduleEnabled)
                        if viewModel.scheduleEnabled {
                            DatePicker("Publish at", selection: $viewModel.publishAt, in: Date()..., displayedComponents: [.date, .hourAndMinute])
                        }
                    }

                    if !viewModel.possibleDuplicates.isEmpty {
                        UploadCardSection("Already on Nyxframe", "sparkle.magnifyingglass") {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 8) {
                                    ForEach(viewModel.possibleDuplicates) { match in
                                        duplicateThumbnail(match)
                                    }
                                }
                            }
                        }
                    }
                    }
                }
            }
            .padding()
            .animation(.easeOut(duration: 0.25), value: viewModel.hasFiles)
        }
        .safeAreaInset(edge: .bottom) {
            publishBar
        }
        .navigationBarTitleDisplayMode(.inline)
        .nyxScreen()
        .sheet(isPresented: $showingPostPicker) {
            PostPickerSheet { tags, replace, _ in
                viewModel.details.tags = TagMerge.apply(tags, to: viewModel.details.tags, replace: replace).tags
                Haptics.light()
            }
        }
        .task { await viewModel.loadCategories() }
        .task(id: viewModel.files.count) { await viewModel.refreshQuota() }
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button { showingRecent = true } label: { Label("Recent uploads", systemImage: "clock.arrow.circlepath") }
            }
        }
        .sheet(isPresented: $showingRecent) {
            RecentUploadsSheet(viewModel: viewModel)
        }
        .alert("Already posted", isPresented: Binding(get: { !viewModel.exactCopies.isEmpty }, set: { if !$0 { viewModel.exactCopies = [] } })) {
            Button("Upload anyway") {
                Task {
                    let count = viewModel.files.count
                    if await viewModel.confirmCopies() {
                        queuedCount = count
                        showingQueued = true
                        viewModel.reset()
                    }
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(viewModel.exactCopies.prefix(3).map { ($0.own ? "You posted “" : "Already on the site: “") + $0.title + "”" }.joined(separator: "\n"))
        }
        // "Queued", not "complete": the transfers run in
        // BackgroundUploadManager; the real outcome arrives later as a
        // separate notice (ImageGalleryApp.swift's completionNotice alert).
        .alert(queuedCount > 1 ? "Uploading \(queuedCount) files in the background" : "Uploading in the background", isPresented: $showingQueued) {
            Button("OK") {}
        } message: {
            Text("You can leave this screen — we'll let you know when it's ready.")
        }
    }

    /// A text field bound to an optional detail (empty = nil).
    private func optionalText(_ key: WritableKeyPath<UploadFileDetails, String?>) -> Binding<String> {
        Binding(get: { viewModel.details[keyPath: key] ?? "" }, set: { viewModel.details[keyPath: key] = $0.isEmpty ? nil : $0 })
    }

    // MARK: Category helpers

    private var selectedCategory: CategorySummary? {
        viewModel.categories.first { formSameName(a: $0.name, b: viewModel.details.categoryName) }
    }

    /// The chosen category's subcategories not picked yet.
    private var subcategorySuggestions: [String]? {
        let picked = viewModel.details.subcategoryList
        return selectedCategory?.subcategories?.map(\.name).filter { name in !picked.contains { formSameName(a: $0, b: name) } }
    }

    private func addSubcategory(_ name: String) {
        var list = viewModel.details.subcategoryList
        guard list.count < Int(formMaxSubcategories()) else { return }
        list.append(name)
        viewModel.details.subcategories = list.joined(separator: ", ")
    }

    private func extraName(_ slot: Int) -> String {
        viewModel.details.extraCategories.indices.contains(slot) ? viewModel.details.extraCategories[slot] : ""
    }

    private func extraBinding(_ slot: Int) -> Binding<String> {
        Binding(get: { extraName(slot) }, set: { value in
            var list = viewModel.details.extraCategories
            while list.count <= slot { list.append("") }
            list[slot] = String(value.prefix(80))
            while let last = list.last, last.isEmpty { list.removeLast() }
            viewModel.details.extraCategories = list
        })
    }

    /// Existing categories matching what's typed (the website's dropdown
    /// ranking, from the Rust form rules), minus ones already used.
    private func extraSuggestions(_ query: String) -> [String] {
        let used = [viewModel.details.categoryName] + viewModel.details.extraCategories
        let names = viewModel.categories.map(\.name).filter { name in !used.contains { formSameName(a: $0, b: name) } }
        return formRank(query: query, options: names, limit: 8).map { names[Int($0)] }
    }

    private func isExistingCategory(_ name: String) -> Bool {
        viewModel.categories.contains { formSameName(a: $0.name, b: name) }
    }

    /// Extra-category fields shown: the filled ones plus one empty, up to
    /// the limit (6 past the main category).
    private var extraSlotCount: Int {
        let maxExtra = max(1, Int(formMaxCategories()) - 1)
        let filled = viewModel.details.extraCategories.lastIndex { !$0.trimmingCharacters(in: .whitespaces).isEmpty }.map { $0 + 1 } ?? 0
        return min(maxExtra, filled + 1)
    }

    /// The slot suggestions fill: the first one that doesn't hold a real
    /// category yet (none once all shown slots do).
    private var activeExtraSlot: Int? {
        (0..<extraSlotCount).first { !isExistingCategory(extraName($0)) }
    }

    private func pickExtra(_ name: String) {
        guard let slot = activeExtraSlot else { return }
        extraBinding(slot).wrappedValue = name
    }

    private var publishBar: some View {
        Button {
            Task {
                let count = viewModel.files.count
                if await viewModel.submit() {
                    queuedCount = count
                    showingQueued = true
                    viewModel.reset()
                }
            }
        } label: {
            Group {
                if viewModel.isUploading && viewModel.uploadProgress > 0 {
                    ProgressView(value: viewModel.uploadProgress).tint(.white).frame(maxWidth: 120)
                } else if viewModel.isUploading {
                    ProgressView().tint(.white)
                } else {
                    Label(viewModel.isBulk ? "Publish \(viewModel.files.count) files" : "Publish", systemImage: "arrow.up.circle.fill").font(.headline)
                }
            }
        }
        .buttonStyle(NyxPrimaryButtonStyle())
        .disabled(!canSubmit)
        .padding(.horizontal)
        .padding(.vertical, 10)
        .background(Nyx.skyTop.opacity(0.85).background(.ultraThinMaterial).ignoresSafeArea(edges: .bottom))
        .overlay(alignment: .top) { Rectangle().fill(Nyx.hairline).frame(height: 1) }
    }

    @ViewBuilder
    private func duplicateThumbnail(_ match: DuplicateMatch) -> some View {
        VStack(spacing: 2) {
            if let urlString = match.thumbUrl, let url = URL(string: urlString) {
                CachedAsyncImage(url: url) { phase in
                    switch phase {
                    case .success(let image):
                        image.resizable().scaledToFill()
                    default:
                        Rectangle().fill(Color.white.opacity(0.06))
                    }
                }
                .frame(width: 56, height: 56)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Nyx.hairline))
            }
            Text(match.title?.nilIfEmpty ?? "Untitled")
                .font(.caption2)
                .lineLimit(1)
                .frame(width: 56)
        }
    }
}
