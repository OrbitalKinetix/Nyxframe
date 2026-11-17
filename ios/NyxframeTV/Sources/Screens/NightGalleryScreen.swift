import SwiftUI
import UIKit

/// Night Gallery: the site's pictures as an ambient picture frame. The deck
/// (order, side-by-side pairs for portraits, each slide's slow motion)
/// comes from the server through the Rust core; this crossfades it, shows
/// the clock and moon (Rust `moonPhase`), and keeps the TV awake.
/// Remote: left/right skip, Play/Pause pauses, up/down hides the captions.
struct NightGalleryScreen: View {
    let query: String

    @State private var deck: GalleryDeck?
    @State private var problem: String?
    @State private var index = 0
    @State private var paused = false
    @State private var showInfo = true
    @State private var moving = false
    @State private var now = Date()

    private static let interval: UInt64 = 12_000_000_000

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            if let slide = current {
                slideView(slide)
                    .id(index)
                    .transition(.opacity.animation(.easeInOut(duration: 1.6)))
                overlay(slide)
            } else if let problem {
                TVMessageView(systemImage: "moon.stars", title: "Night Gallery", message: problem)
            } else {
                ProgressView()
            }
        }
        .toolbar(.hidden, for: .tabBar)
        .focusable()
        .onMoveCommand { direction in
            switch direction {
            case .left: step(-1)
            case .right: step(1)
            default: withAnimation { showInfo.toggle() }
            }
        }
        .onPlayPauseCommand { paused.toggle() }
        .onAppear { UIApplication.shared.isIdleTimerDisabled = true }
        .onDisappear { UIApplication.shared.isIdleTimerDisabled = false }
        .task {
            do {
                let d = try await NyxCoreBridge.shared.nightGallery(query: query, landscape: true)
                if d.slides.isEmpty { problem = "Nothing to show here yet." } else { deck = d; restartMotion(); preload(1) }
            } catch {
                problem = error.coreMessage
            }
        }
        .task(id: "\(index)|\(paused)|\(deck != nil)") {
            guard !paused, (deck?.slides.count ?? 0) > 1 else { return }
            try? await Task.sleep(nanoseconds: Self.interval)
            guard !Task.isCancelled else { return }
            step(1)
        }
        .task {
            while !Task.isCancelled {
                now = Date()
                try? await Task.sleep(nanoseconds: 15_000_000_000)
            }
        }
    }

    private var current: GallerySlide? {
        guard let slides = deck?.slides, slides.indices.contains(index) else { return nil }
        return slides[index]
    }

    @ViewBuilder
    private func slideView(_ slide: GallerySlide) -> some View {
        ZStack {
            // A blurred copy of the first picture fills the screen behind.
            CachedAsyncImage(url: URL(string: slide.pictures.first?.src ?? "")) { phase in
                if case .success(let image) = phase { image.resizable().scaledToFill().blur(radius: 50).opacity(0.45) }
            }
            .ignoresSafeArea()
            HStack(spacing: 40) {
                ForEach(slide.pictures, id: \.id) { pic in
                    CachedAsyncImage(url: URL(string: pic.src)) { phase in
                        if case .success(let image) = phase {
                            image.resizable().scaledToFit().shadow(color: .black.opacity(0.6), radius: 40, y: 20)
                        } else if case .failure = phase {
                            Image(systemName: "photo").font(.system(size: 80)).foregroundStyle(.secondary)
                        } else {
                            ProgressView()
                        }
                    }
                }
            }
            .padding(60)
            .scaleEffect(scale(slide))
            .offset(offset(slide))
            .animation(.linear(duration: 14), value: moving)
        }
        .clipped()
    }

    private func scale(_ slide: GallerySlide) -> CGFloat {
        switch slide.motion {
        case "zoom-in": return moving ? 1.07 : 1.0
        case "zoom-out": return moving ? 1.0 : 1.07
        default: return 1.06
        }
    }

    private func offset(_ slide: GallerySlide) -> CGSize {
        let d: CGFloat = 30
        switch slide.motion {
        case "drift-left": return CGSize(width: moving ? -d : d, height: 0)
        case "drift-right": return CGSize(width: moving ? d : -d, height: 0)
        case "drift-up": return CGSize(width: 0, height: moving ? -d : d)
        default: return .zero
        }
    }

    private func overlay(_ slide: GallerySlide) -> some View {
        VStack {
            Spacer()
            HStack(alignment: .bottom) {
                if showInfo {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("\((deck?.title ?? "").uppercased()) · \(index + 1) / \(deck?.slides.count ?? 0)")
                            .font(.caption.weight(.bold)).tracking(3).foregroundStyle(TVTheme.ember)
                        Text(slide.pictures.map(\.title).joined(separator: " · ")).font(.title2.bold())
                        Text(Array(Set(slide.pictures.map(\.who).filter { !$0.isEmpty })).map { "by \($0)" }.joined(separator: ", "))
                            .font(.callout).foregroundStyle(.secondary)
                        if paused { Label("Paused", systemImage: "pause.fill").font(.caption) }
                    }
                    .shadow(color: .black, radius: 12)
                    .transition(.opacity)
                }
                Spacer()
                VStack(alignment: .trailing, spacing: 4) {
                    Text(now.formatted(date: .omitted, time: .shortened)).font(.system(size: 76, weight: .semibold, design: .rounded)).monospacedDigit()
                    Text(now.formatted(.dateTime.weekday(.wide).month(.wide).day())).font(.callout).foregroundStyle(.secondary)
                    Text(moonPhase(unixMs: now.timeIntervalSince1970 * 1000)).font(.title2)
                }
                .shadow(color: .black, radius: 12)
            }
            .padding(70)
        }
    }

    private func step(_ delta: Int) {
        guard let n = deck?.slides.count, n > 0 else { return }
        withAnimation(.easeInOut(duration: 1.6)) { index = (index + delta + n) % n }
        restartMotion()
        preload(1)
    }

    private func restartMotion() {
        moving = false
        DispatchQueue.main.async { moving = true }
    }

    private func preload(_ ahead: Int) {
        guard let slides = deck?.slides, !slides.isEmpty else { return }
        let next = slides[(index + ahead) % slides.count]
        ImageCache.shared.preload(urls: next.pictures.compactMap { URL(string: $0.src) })
    }
}
