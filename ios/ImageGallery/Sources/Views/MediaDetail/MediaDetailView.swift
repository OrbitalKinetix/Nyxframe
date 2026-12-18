import SwiftUI
import UIKit

struct MediaDetailView: View {
    @StateObject private var viewModel: MediaDetailViewModel
    @EnvironmentObject private var session: SessionStore
    @State private var showingReport = false
    @State private var handoffAt: Double?
    @State private var reposting = false
    @State private var repostNote = ""
    @State private var showingEdit = false
    @State private var showingAgeVerification = false
    @State private var showingFullScreen = false
    @State private var originalURL: URL?
    @State private var showingOriginalInApp = false
    @State private var videoController: VideoPlayerController?
    /// Seeded from this device's own last explicit pick rather than
    /// always "original": someone on a capped connection who chooses 480p
    /// means it for their connection, not for one post. Web does the same
    /// (MediaDetailPage's `getPlayerPref("quality", ...)`).
    @State private var videoQuality = PlaybackPreferences.quality
    /// True once the backend reports a generated caption track for this
    /// post, which changes WHICH manifest the player is pointed at -- see
    /// `videoQualityURL`.
    @State private var hasCaptions = false
    /// Bumped to scroll the player back into view (a timestamp or chapter
    /// tapped further down the page).
    @State private var scrollToPlayer = 0
    // Nocturne: heatmap / moments / scenes, palette, look-alikes, clips, parties.
    @State private var nocturne: NocturneExtras?
    @State private var palette: [PaletteSwatch] = []
    @State private var lookAlikes: [FeedItem] = []
    @State private var clipAt: (position: Double, duration: Double)?
    @State private var party: WatchPartyController?
    @State private var partyProblem: String?
    @ObservedObject private var offline = OfflineStore.shared
    private let joinPartyCode: String?
    private let linkStart: Double?

    /// Until the server's list loads. There is no "Original" choice: the
    /// server names the full-quality stream by its size ("1080p", key
    /// "original"), and a size the source doesn't exceed redirects to it.
    private static let qualityOptions: [(String, String)] = [
        ("auto", "Auto"),
        ("1080p", "1080p HD"),
        ("720p", "720p"),
        ("480p", "480p"),
        ("360p", "360p"),
        ("144p", "144p"),
    ]

    /// `partyCode`: join that watch party once the video is ready.
    /// `startAt`: start there (clip links, `nyxframe://media/ID?t=65`).
    init(mediaId: Int, partyCode: String? = nil, startAt: Double? = nil) {
        _viewModel = StateObject(wrappedValue: MediaDetailViewModel(mediaId: mediaId))
        joinPartyCode = partyCode
        linkStart = startAt
    }

    @Environment(\.nyxTabIsActive) private var tabIsActive

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    if let media = viewModel.media {
                        mediaViewer(media)
                            .id("player")
                            .overlay { if let party { PartyReactionsOverlay(party: party) } }

                        if let party {
                            WatchPartyPanel(party: party) { leaveParty() }
                                .padding(.horizontal, 16)
                        } else if let partyProblem {
                            Text(partyProblem).font(.footnote).foregroundStyle(Nyx.ember).padding(.horizontal, 16)
                        }
                        if let n = nocturne, !n.scenes.isEmpty {
                            SceneStrip(scenes: n.scenes, sheetURL: n.sheetUrl.flatMap(URL.init(string:)), current: -1) { seekVideo(to: $0) }
                                .padding(.horizontal, 16)
                        }

                        infoPanel(media)
                        if !lookAlikes.isEmpty {
                            LookAlikesRail(items: lookAlikes).padding(.horizontal, 16)
                        }
                        similarSection
                        commentsPanel
                        ExternalCommentsSection(viewModel: viewModel)
                    } else if viewModel.isLoading {
                        ProgressView()
                            .frame(maxWidth: .infinity)
                            .padding(.top, 120)
                    } else if let errorMessage = viewModel.errorMessage {
                        InlineErrorView(message: errorMessage) { await viewModel.load() }
                            .padding(.top, 40)
                    }
                }
                .padding(.bottom, 32)
            }
            .onChange(of: scrollToPlayer) { _ in
                withAnimation(.easeOut(duration: 0.3)) { proxy.scrollTo("player", anchor: .top) }
            }
        }
        // Timestamps in descriptions open as nyxseek://<seconds>.
        .environment(\.openURL, OpenURLAction { url in
            guard url.scheme == "nyxseek" else { return .systemAction }
            if let seconds = Double(url.lastPathComponent) { seekVideo(to: seconds) }
            return .handled
        })
        .background(ambientBackdrop)
        .hidesDock()
        .navigationTitle(viewModel.media?.title ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(Color.black.opacity(0.92), for: .navigationBar)
        .toolbarBackground(.visible, for: .navigationBar)
        .task {
            await viewModel.load()
            setUpVideoControllerIfNeeded()
            if let media = viewModel.media { await loadPlaybackExtras(for: media) }
        }
        .task(id: viewModel.media?.id) { await loadNocturne() }
        .task { viewModel.startViewingHeartbeat() }
        .sheet(isPresented: Binding(get: { clipAt != nil }, set: { if !$0 { clipAt = nil } })) {
            if let media = viewModel.media, let at = clipAt {
                ClipSheet(mediaId: media.id, accessQuery: Self.accessQuery(media), duration: at.duration, position: at.position, downloadsAllowed: media.downloadsEnabled == true || media.userId == session.currentUser?.id)
            }
        }
        .sheet(isPresented: $showingReport) { ReportSheet(viewModel: viewModel) }
        .sheet(isPresented: Binding(get: { handoffAt != nil }, set: { if !$0 { handoffAt = nil } })) {
            HandoffSheet(mediaId: Int64(viewModel.media?.id ?? 0), seconds: handoffAt ?? 0)
        }
        .sheet(isPresented: $showingEdit) { MediaEditSheet(viewModel: viewModel) }
        // Owner-only, and driven off the loaded media rather than a passed-in
        // flag so it stays correct when the view model reloads the post.
        .toolbar {
            if let media = viewModel.media,
               let viewerId = session.currentUser?.id,
               media.userId == viewerId {
                ToolbarItem(placement: .primaryAction) {
                    Button { showingEdit = true } label: { Label("Edit", systemImage: "pencil") }
                }
            }
        }
        .sheet(isPresented: $showingAgeVerification, onDismiss: { Task { await viewModel.load() } }) { AgeVerificationView() }
        // isPresented + a separately-stored URL, not .sheet(item:) -- URL
        // doesn't conform to Identifiable, and this matches the same
        // pattern StudioView/CollectionsListView already use for their own
        // "optional URL drives a sheet" cases (showingDownloadShare +
        // downloadURL).
        .sheet(isPresented: $showingOriginalInApp) {
            if let originalURL { InAppSafariView(url: originalURL) }
        }
        .fullScreenCover(isPresented: $showingFullScreen) {
            if let media = viewModel.media {
                FullScreenMediaView(
                    media: media,
                    // "Play all": images only (see FullScreenMediaView's
                    // header comment for why video stays single-item) --
                    // the current post plus its "More like this" rail is
                    // the one ordered list MediaDetailView has on hand,
                    // there being no shared lightbox/grid-with-index
                    // concept on iOS the way web's Lightbox has.
                    slideshowItems: media.isVideo ? [] : ([media] + viewModel.similar.filter { !$0.isVideo }),
                    videoController: videoController,
                    qualityOptions: Self.qualityOptions,
                    videoQuality: videoQuality,
                    onQualityChange: { changeQuality($0, media: media) }
                )
            }
        }
        .onChange(of: viewModel.media?.id) { newId in
            // load() sets the media right after the .task above already made
            // a controller for it: keep that one. Replacing it here used to
            // leave the first controller playing audio off screen while the
            // new one (handed to the same, already-appeared player view)
            // never started -- spinner + sound, then a duplicate stream.
            guard let newId else { return }
            if videoController?.mediaId == newId { return }
            videoQuality = PlaybackPreferences.quality
            hasCaptions = false
            videoController?.shutdown()
            videoController = nil
            setUpVideoControllerIfNeeded()
            if let media = viewModel.media {
                Task { await loadPlaybackExtras(for: media) }
            }
        }
        // The shell keeps other tabs alive without ever calling
        // onDisappear on them, so leaving this tab has to pause playback
        // explicitly -- otherwise a video keeps playing, with sound, from
        // a tab nobody is looking at.
        .onChange(of: tabIsActive) { isActive in
            if !isActive {
                videoController?.pause()
                viewModel.stopViewingHeartbeat()
            } else {
                viewModel.startViewingHeartbeat()
            }
        }
        .onAppear { setUpVideoControllerIfNeeded() }
        .onDisappear {
            videoController?.pause()
            viewModel.stopViewingHeartbeat()
            leaveParty()
        }
    }

    // MARK: Theatre layout

    /// The theatre: black around the stage, the page's usual dark below.
    private var ambientBackdrop: some View {
        ZStack(alignment: .top) {
            NyxBackdrop()
            VStack(spacing: 0) {
                Color.black.frame(height: 320)
                LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: 160)
                Spacer()
            }
            RadialGradient(colors: [Color.accentColor.opacity(0.22), .clear], center: UnitPoint(x: 0.5, y: 0.42), startRadius: 10, endRadius: 320)
                .frame(height: 700)
                .allowsHitTesting(false)
        }
        .ignoresSafeArea()
    }

    private func infoPanel(_ media: MediaItem) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Text((media.isVideo ? "FILM" : "PLATE") + (media.categoryName.map { " · \($0.uppercased())" } ?? ""))
                        .font(Nyx.eyebrow)
                        .tracking(2)
                        .foregroundStyle(Color.accentColor)
                        .lineLimit(1)
                    Rectangle().fill(Nyx.hairline).frame(height: 1)
                    Text("№ \(media.id)").font(Nyx.mono(10)).foregroundStyle(Nyx.dim)
                }
                Text(media.title?.nilIfEmpty ?? "Untitled")
                    .font(Nyx.display(30))
                    .foregroundStyle(Nyx.ink)
                    .fixedSize(horizontal: false, vertical: true)
                Text(statsLine(media).uppercased())
                    .font(Nyx.mono(11))
                    .foregroundStyle(Nyx.mist)
            }

            UploaderRow(media: media)

            if let viewingNow = viewModel.viewingNow, viewingNow >= 2 {
                HStack(spacing: 8) {
                    Circle().fill(Nyx.ember).frame(width: 7, height: 7).nyxGlow(Nyx.ember, radius: 6)
                    Text("\(viewingNow) WATCHING NOW").font(Nyx.mono(10, weight: .bold)).tracking(1).foregroundStyle(Nyx.ember)
                }
            }

            MediaActionBar(
                media: media,
                isTogglingLike: viewModel.isTogglingLike,
                isTogglingBookmark: viewModel.isTogglingBookmark,
                onLike: { Task { await viewModel.toggleLike() } },
                onBookmark: { Task { await viewModel.toggleBookmark() } },
                onReport: { showingReport = true },
                onOpenOriginal: { openOriginal(media) },
                onDownload: { viewModel.downloadToDevice() },
                offlineLabel: offlineLabel(media),
                onSaveOffline: media.isVideo ? { OfflineStore.shared.save(media) } : nil,
                onHandoff: media.isVideo ? { handoffAt = videoController?.player?.currentTime().seconds ?? 0 } : nil,
                onRepost: (session.currentUser != nil && media.userId != session.currentUser?.id) ? { repostNote = ""; reposting = true } : nil
            )
            .alert("Repost to your channel", isPresented: $reposting) {
                TextField("Add a note (optional)", text: $repostNote)
                Button("Repost") {
                    let note = repostNote
                    Task { _ = try? await NyxCoreBridge.shared.repost(mediaId: Int64(media.id), note: note) }
                }
                Button("Cancel", role: .cancel) {}
            }

            // Description card, like the website's: stats line, text, tags.
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Text("NOTES").font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.mist)
                    Rectangle().fill(Nyx.hairline).frame(height: 1)
                }
                if let eyebrow = metaLine(media) {
                    Text(eyebrow.uppercased()).font(Nyx.mono(10, weight: .semibold)).foregroundStyle(Nyx.dim)
                }
                descriptionBody(media)
                if media.isVideo, media.locked != true {
                    let chapters = chapterList(media)
                    if !chapters.isEmpty {
                        chaptersRow(chapters)
                    }
                }
                if !palette.isEmpty, media.locked != true {
                    PaletteStrip(swatches: palette)
                }
                if let tags = media.tags, !tags.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(tags, id: \.self) { tag in
                                NyxTag(text: "#\(tag)")
                            }
                        }
                    }
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .nyxGlass(radius: Nyx.Radius.panel)

            ReactionTray(reactions: viewModel.reactions) { emoji in
                Task { await viewModel.react(emoji: emoji) }
            }

            if session.currentUser != nil {
                PersonalTagsSection(viewModel: viewModel)
            }

            if let viewerId = session.currentUser?.id, media.userId == viewerId {
                DisclosureGroup("Edit history") {
                    MediaEditHistoryView(viewModel: viewModel)
                        .padding(.top, 8)
                }
                .font(Nyx.mono(12, weight: .semibold))
                .tint(Nyx.mist)
            }
        }
        .padding(.horizontal, 16)
    }

    /// The post's description (links and timestamps tappable), or the
    /// source video's when the post has none; with both, the source's is
    /// tucked under a disclosure -- like the website.
    @ViewBuilder
    private func descriptionBody(_ media: MediaItem) -> some View {
        let own = media.description?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let source = viewModel.externalDescription?.description?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        if let own {
            RichDescriptionText(text: own)
            if let source {
                DisclosureGroup {
                    RichDescriptionText(text: source).padding(.top, 6)
                } label: {
                    Label("Description from YouTube", systemImage: "play.rectangle").font(.footnote.weight(.semibold))
                }
                .tint(Nyx.mist)
            }
        } else if let source {
            VStack(alignment: .leading, spacing: 6) {
                Label("From the YouTube video", systemImage: "play.rectangle")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Nyx.mist)
                RichDescriptionText(text: source)
            }
        } else {
            Text("No description.").font(.callout).foregroundStyle(Nyx.dim)
        }
    }

    /// Chapters from the post's own description, else the source video's.
    private func chapterList(_ media: MediaItem) -> [VideoChapter] {
        let own = chaptersFromDescription(text: media.description ?? "")
        if !own.isEmpty { return own }
        return (viewModel.externalDescription?.chapters ?? []).map { VideoChapter(start: $0.start, title: $0.title) }
    }

    private func chaptersRow(_ chapters: [VideoChapter]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("CHAPTERS").font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.mist)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(Array(chapters.enumerated()), id: \.offset) { _, chapter in
                        Button { seekVideo(to: chapter.start) } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(playerFormatTime(seconds: chapter.start))
                                    .font(Nyx.mono(11, weight: .bold))
                                    .foregroundStyle(Color.accentColor)
                                Text(chapter.title)
                                    .font(.system(size: 13, weight: .medium, design: .serif))
                                    .foregroundStyle(Nyx.ink)
                                    .lineLimit(2)
                                    .multilineTextAlignment(.leading)
                            }
                            .frame(width: 132, alignment: .leading)
                            .padding(10)
                            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Nyx.skyTop.opacity(0.7)))
                            .overlay(alignment: .leading) { Capsule().fill(Nyx.neon()).frame(width: 2).padding(.vertical, 8) }
                            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Nyx.hairline))
                        }
                        .buttonStyle(NyxPressStyle(scale: 0.96))
                    }
                }
            }
        }
    }

    private func seekVideo(to seconds: Double) {
        guard let controller = videoController else { return }
        controller.seek(to: seconds)
        scrollToPlayer += 1
        Haptics.light()
    }

    private var commentsPanel: some View {
        VStack(alignment: .leading, spacing: 14) {
            NyxRule(label: "Letters")
            CommentsSection(viewModel: viewModel)
        }
        .padding(.horizontal, 16)
    }

    /// "Up next": the related posts as a list, like the website's sidebar.
    @ViewBuilder
    private var similarSection: some View {
        if !viewModel.similar.isEmpty {
            VStack(alignment: .leading, spacing: 14) {
                NyxIndexHeader(kicker: "Up next", title: "More like this") {
                    if viewModel.media?.isVideo == false {
                        NavigationLink { VisualSearchView(seedMediaId: viewModel.mediaId) } label: {
                            HStack(spacing: 4) {
                                Text("LOOKS SIMILAR")
                                Image(systemName: "arrow.right").font(.system(size: 10, weight: .bold))
                            }
                        }
                    }
                }
                .padding(.horizontal, -4)
                ForEach(Array(viewModel.similar.prefix(8).enumerated()), id: \.element.id) { offset, item in
                    NavigationLink { MediaDetailView(mediaId: item.id) } label: {
                        HStack(alignment: .center, spacing: 12) {
                            Text(Nyx.index(offset + 1))
                                .font(.system(size: 26, weight: .black, design: .serif))
                                .foregroundStyle(offset == 0 ? AnyShapeStyle(Nyx.neon()) : AnyShapeStyle(Nyx.dim))
                                .frame(width: 34, alignment: .leading)
                            CinemaPosterImage(item: item)
                                .frame(width: 132, height: 74)
                                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Nyx.hairline))
                            VStack(alignment: .leading, spacing: 5) {
                                Text(item.title?.nilIfEmpty ?? "Untitled")
                                    .font(.system(size: 15, weight: .semibold, design: .serif))
                                    .foregroundStyle(Nyx.ink)
                                    .lineLimit(2)
                                    .multilineTextAlignment(.leading)
                                Text(CinemaFormat.byline(item).uppercased()).font(Nyx.mono(9)).foregroundStyle(Nyx.dim).lineLimit(1)
                            }
                            Spacer(minLength: 0)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(NyxPressStyle(scale: 0.98))
                }
            }
            .padding(.horizontal, 16)
        }
    }

    /// "1.2K views · 3 days ago"
    private func statsLine(_ media: MediaItem) -> String {
        var parts = ["\(CinemaFormat.compact(media.views ?? 0)) views"]
        if media.createdAt != nil { parts.append(DateFormatting.relative(media.createdAt)) }
        return parts.joined(separator: " · ")
    }

    /// "Wallpapers · 3 days ago", from whichever of the two is known.
    private func metaLine(_ media: MediaItem) -> String? {
        var parts: [String] = []
        let categories = ([media.categoryName?.nilIfEmpty] + (media.extraCategories ?? []).map { Optional($0.name) }).compactMap { $0 }
        if !categories.isEmpty { parts.append(categories.joined(separator: ", ")) }
        if media.createdAt != nil { parts.append(DateFormatting.relative(media.createdAt)) }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// Real HLS instead of a single Range-served file: AVPlayer has native
    /// HLS support, so this is purely a URL swap. "original" points straight
    /// at that one rendition's own playlist (a fast `-c copy` remux, no
    /// re-encode -- see the server's ensure_hls_variant), NOT the master
    /// playlist -- previously it did, and that's very likely why "original
    /// quality just loads forever" was reported: master.m3u8 hands AVPlayer
    /// genuine ABR across all 4 transcoded renditions, and on a cold
    /// connection/cache, AVPlayer has no bandwidth history to negotiate
    /// with, so it can end up waiting on a rendition that isn't ready yet
    /// (the backend's serve_hls_playlist 503s "still starting up" for up to
    /// 8s server-side while a transcode is in flight, and there's nothing
    /// here retrying that the way the native/hls.js error paths in
    /// VideoPlayer.jsx do). The web app hit this exact problem and
    /// deliberately reverted away from master.m3u8 for "original" -- see
    /// videoQualityUrl's comment in utils/media.js -- this brings iOS in
    /// line with that already-proven fix instead of independently
    /// rediscovering it.
    private func videoQualityURL(_ media: MediaItem, quality: String) -> URL? {
        guard let urlString = media.url, var components = URLComponents(string: urlString) else { return nil }
        let accessToken = (components.queryItems ?? []).first { $0.name == "access" }?.value
        guard components.path.hasSuffix("/file") else { return nil }
        let base = String(components.path.dropLast("/file".count))
        // Auto: the full ladder (the original at its real bitrate on top),
        // AVPlayer picking the rung -- the website's Auto. subs=1 adds the
        // captions as a subtitle rendition when they're ready.
        if quality == "auto" {
            components.path = base + "/hls/master.m3u8"
            var items = [URLQueryItem(name: "v", value: "2")]
            if hasCaptions { items.append(URLQueryItem(name: "subs", value: "1")) }
            if let accessToken { items.append(URLQueryItem(name: "access", value: accessToken)) }
            components.queryItems = items
            return components.url
        }
        let rendition = (quality == "original" || quality.isEmpty || quality == "high") ? "original" : quality
        // Direct play: the stored file itself for "original", when it's a
        // format AVPlayer plays as-is and there are no captions (captions
        // need a manifest -- see below).
        if rendition == "original", media.directPlay == true, !hasCaptions {
            return URL(string: urlString)
        }
        // With captions available, point at the per-quality MASTER rather
        // than the rendition playlist. AVPlayer cannot side-load a
        // subtitle file the way a browser can attach a <track> -- a
        // subtitle rendition declared in a manifest is the only route it
        // has -- and AVKit then surfaces its own caption button and
        // honours the system's Closed Captions accessibility setting for
        // free.
        //
        // This master wraps exactly ONE rendition (see
        // video_extras.serve_quality_master), so it changes nothing about
        // which video segments get fetched. That matters: the site-wide
        // master.m3u8 offers real ABR across the whole ladder, and
        // pointing iOS at THAT is what caused "original quality just
        // loads forever" and was reverted -- AVPlayer picks a level from
        // a bandwidth estimate it doesn't have yet on a cold connection.
        // The explicit quality the viewer chose stays exactly as it is.
        components.path = base + "/hls/\(rendition)/" + (hasCaptions ? "master.m3u8" : "playlist.m3u8")
        components.queryItems = accessToken.map { [URLQueryItem(name: "access", value: $0)] }
        return components.url
    }

    /// The rendition playlist for the same quality -- the document that
    /// actually 503s while a transcode is cold, which is what the
    /// controller's readiness preflight has to wait on. See
    /// `VideoPlayerController.preflightURL`.
    private func variantPlaylistURL(_ media: MediaItem, quality: String) -> URL? {
        guard hasCaptions, quality != "auto" else { return nil }
        guard let urlString = media.url, var components = URLComponents(string: urlString) else { return nil }
        let accessToken = (components.queryItems ?? []).first { $0.name == "access" }?.value
        guard components.path.hasSuffix("/file") else { return nil }
        let base = String(components.path.dropLast("/file".count))
        let rendition = (quality == "original" || quality.isEmpty || quality == "high") ? "original" : quality
        components.path = base + "/hls/\(rendition)/playlist.m3u8"
        components.queryItems = accessToken.map { [URLQueryItem(name: "access", value: $0)] }
        return components.url
    }

    /// Asks the backend whether this post has a caption track yet, and
    /// starts generating one if not. Cheap, and deliberately fire and
    /// forget: captions are a background nicety, so a failure here just
    /// means the player keeps the manifest it already has.
    private func loadPlaybackExtras(for media: MediaItem) async {
        guard media.isVideo, !hasCaptions else { return }
        guard let extras = try? await GalleryAPIClient.shared.playbackExtras(mediaId: media.id) else { return }
        guard extras.captions?.status == "ready" else { return }
        hasCaptions = true
        // Re-point the live player at the captioned manifest. setURL
        // carries the current position across (see VideoPlayerController),
        // so this is invisible beyond the caption button appearing.
        if let controller = videoController, let url = videoQualityURL(media, quality: videoQuality) {
            controller.setURL(url, quality: videoQuality, preflightURL: variantPlaylistURL(media, quality: videoQuality))
        }
    }

    // open_original_in_new_tab -- web's literal "new tab" framing doesn't
    // map 1:1 to iOS (there's no tab to stay on), so the natural
    // equivalent is "leave the app" (launch system Safari) vs. "stay in
    // the app" (an embedded SFSafariViewController sheet). This is the
    // one iOS action MediaActionBar never had at all before this -- there
    // was no "Open Original" anywhere in the app, unlike web's
    // MediaActionPanel.
    private func openOriginal(_ media: MediaItem) {
        guard let urlString = media.url, let url = URL(string: urlString) else { return }
        if session.currentUser?.userSettings?.openOriginalInNewTab == true {
            UIApplication.shared.open(url)
        } else {
            originalURL = url
            showingOriginalInApp = true
        }
    }

    /// "Saved offline" / "Saving 40%" / nil (not saved: "Save offline").
    private func offlineLabel(_ media: MediaItem) -> String? {
        guard let item = offline.item(media.id) else { return nil }
        switch item.state {
        case .ready: return "Saved offline"
        case .downloading: return "Saving offline · \(Int(item.progress * 100))%"
        case .failed: return "Save offline (try again)"
        default: return "Saving offline…"
        }
    }

    private func setUpVideoControllerIfNeeded() {
        guard videoController == nil, let media = viewModel.media, media.isVideo else { return }
        // A saved copy plays from the phone (no connection needed).
        let local = OfflineStore.shared.localURL(media.id)
        guard let url = local ?? videoQualityURL(media, quality: videoQuality) else { return }
        videoController = VideoPlayerController(
            url: url,
            mediaId: media.id,
            quality: local == nil ? videoQuality : "original",
            title: media.title?.nilIfEmpty ?? "Nyxframe video",
            author: media.displayName ?? media.username,
            // Doubles as the lock screen's artwork. The thumbnail, not
            // the original: this is displayed at a few hundred points and
            // gets fetched on every video, so the multi-MB source would
            // be pure waste.
            artworkURL: media.thumbUrl.flatMap(URL.init(string:)),
            preflightURL: local == nil ? variantPlaylistURL(media, quality: videoQuality) : nil
        )
        if media.directPlay == true { videoController?.fallbackURL = media.url.flatMap(URL.init(string:)) }
        if let t = linkStart, t > 0 { videoController?.seek(to: t) }
    }

    private func changeQuality(_ quality: String, media: MediaItem) {
        guard quality != videoQuality else { return }
        videoQuality = quality
        // Every call here comes from the quality menu, i.e. is a
        // deliberate choice -- the player never picks a rendition for
        // itself on iOS the way web's codec fallback does, so there is no
        // automatic switch that could pollute this.
        PlaybackPreferences.quality = quality
        guard let controller = videoController, let url = videoQualityURL(media, quality: quality) else { return }
        controller.setURL(url, quality: quality, preflightURL: variantPlaylistURL(media, quality: quality))
    }

    /// "access=..." from the post's file URL, for the player's own requests.
    static func accessQuery(_ media: MediaItem) -> String {
        MediaItem.accessQuery(media)
    }


    @ViewBuilder
    private func mediaViewer(_ media: MediaItem) -> some View {
        if media.locked == true {
            VStack(spacing: 14) {
                Text("18+")
                    .font(Nyx.display(54))
                    .foregroundStyle(Nyx.neon())
                    .nyxGlow(.accentColor, radius: 18)
                Text("This post is marked 18+. Verify your age to view it.")
                    .font(.system(size: 15, design: .serif))
                    .italic()
                    .multilineTextAlignment(.center)
                    .foregroundStyle(Nyx.mist)
                Button("Verify Age") { showingAgeVerification = true }
                    .buttonStyle(NyxPrimaryButtonStyle())
                    .frame(maxWidth: 220)
            }
            .padding(24)
            .frame(maxWidth: .infinity, minHeight: 240)
            .background(Color.black)
        } else if media.isVideo, let player = videoController {
            NyxPlayerView(
                controller: player,
                mediaId: media.id,
                accessQuery: Self.accessQuery(media),
                qualityOptions: Self.qualityOptions,
                quality: videoQuality,
                onQualityChange: { changeQuality($0, media: media) },
                onExpand: { showingFullScreen = true },
                nocturne: nocturne,
                onClip: { position, duration in clipAt = (position, duration) },
                onParty: { position in Task { await startParty(at: position) } }
            )
            // A different controller is a different player view, so its
            // onAppear (which starts playback) always runs.
            .id(ObjectIdentifier(player))
            .aspectRatio(16 / 9, contentMode: .fit)
            .background(Color.black)
        } else if let urlString = media.previewUrl?.nilIfEmpty ?? media.url, let url = URL(string: urlString) {
            // `previewUrl` is a server-resized/recompressed WEBP (capped at
            // 1920px), not the raw original `url` — this inline viewer is
            // capped in height anyway, so fetching the full multi-MB
            // original here just makes the first paint slow for no visible
            // benefit. `FullScreenMediaView` (reached via `expandButton`
            // below) still uses the true original for full quality once the
            // viewer explicitly asks for it.
            ZoomableAsyncImage(url: url, diagnostics: ImageLoadDiagnosticsContext(mediaId: media.id, mediaKind: media.mediaKind ?? "", context: "media-detail"))
                // An extreme portrait aspect ratio could otherwise stretch
                // to fill most of the screen — cap it so the rest of the
                // page stays reachable.
                .frame(maxHeight: 540)
                .frame(maxWidth: .infinity)
                .background(Color.black)
                .clipped()
                .overlay(alignment: .topTrailing) {
                    expandButton.padding(10)
                }
        }
    }

    // MARK: Nocturne

    private func loadNocturne() async {
        guard let media = viewModel.media, media.locked != true else { return }
        let core = NyxCoreBridge.shared
        let id = Int64(media.id)
        if media.isVideo {
            nocturne = try? await core.nocturneExtras(mediaId: id, accessQuery: Self.accessQuery(media))
        } else {
            lookAlikes = (try? await core.lookAlikes(mediaId: id)) ?? []
        }
        palette = (try? await core.palette(mediaId: id)) ?? []
        if let code = joinPartyCode, party == nil {
            await joinParty(code: code, hostKey: "", invite: "\(LiveConfigService.shared.currentOrigin)/party/\(code)")
        }
    }

    private var partyName: String {
        session.currentUser.map { $0.displayName?.nilIfEmpty ?? $0.username } ?? "Guest"
    }

    private func startParty(at position: Double) async {
        guard party == nil, let media = viewModel.media else { return }
        do {
            let ticket = try await NyxCoreBridge.shared.partyCreate(mediaId: Int64(media.id), position: position)
            await joinParty(code: ticket.code, hostKey: ticket.hostKey, invite: ticket.url)
        } catch {
            partyProblem = error.coreMessage
        }
    }

    private func joinParty(code: String, hostKey: String, invite: String) async {
        // The player is made when the page appears; wait for it briefly.
        for _ in 0..<40 where videoController?.player == nil {
            try? await Task.sleep(nanoseconds: 250_000_000)
        }
        guard let player = videoController?.player else {
            partyProblem = "The video isn't ready yet. Try again in a moment."
            return
        }
        let p = WatchPartyController(code: code, hostKey: hostKey, inviteURL: invite)
        p.start(player: player, name: partyName)
        partyProblem = nil
        party = p
    }

    private func leaveParty() {
        party?.leave()
        party = nil
    }

    private var expandButton: some View {
        NyxOrbButton(systemImage: "arrow.up.left.and.arrow.down.right", label: "View fullscreen") {
            showingFullScreen = true
        }
        .foregroundStyle(.white)
    }
}
