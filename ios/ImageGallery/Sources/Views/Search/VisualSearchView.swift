import PhotosUI
import SwiftUI
import UIKit

/// Reverse/visual image search -- mirrors web's `VisualSearchPage.jsx`.
/// Reached either from Search's camera-icon toolbar button (fresh image
/// pick) or from a post's "Find visually similar" link (`seedMediaId`,
/// which skips the picker and searches immediately on appear).
struct VisualSearchView: View {
    @StateObject private var viewModel: VisualSearchViewModel

    init(seedMediaId: Int? = nil) {
        _viewModel = StateObject(wrappedValue: VisualSearchViewModel(seedMediaId: seedMediaId))
    }

    var body: some View {
        ScrollView {
            VStack(spacing: 16) {
                NyxMasthead(kicker: "Index · By eye", title: "Looks like", subtitle: viewModel.seedMediaId == nil ? "Pick an image and find work that resembles it." : "Work that resembles this post.", size: 38)
                if viewModel.seedMediaId == nil {
                    picker
                        .padding(.horizontal, 16)
                }

                if let errorMessage = viewModel.errorMessage {
                    Text(errorMessage).font(.footnote).foregroundStyle(Nyx.ember)
                }

                if viewModel.isLoading {
                    ProgressView().padding(.top, 24)
                } else if viewModel.hasSearched {
                    if viewModel.items.isEmpty {
                        ContentUnavailableCompat(
                            title: "No visually similar posts found",
                            systemImage: "camera.viewfinder"
                        )
                        .padding(.top, 24)
                    } else {
                        NyxMediaGrid(items: viewModel.items)
                    }
                }
            }
            .padding(.vertical, 16)
        }
        .nyxScreen()
        .navigationBarTitleDisplayMode(.inline)
        .task { await viewModel.loadSeedIfNeeded() }
        .onChange(of: viewModel.pickerItem) { _ in
            Task { await viewModel.handlePickerSelection() }
        }
    }

    private var picker: some View {
        VStack(spacing: 10) {
            PhotosPicker(selection: $viewModel.pickerItem, matching: .images) {
                ZStack {
                    if let data = viewModel.previewData, let uiImage = UIImage(data: data) {
                        Image(uiImage: uiImage)
                            .resizable()
                            .scaledToFit()
                            .frame(maxHeight: 260)
                            .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                    } else {
                        RoundedRectangle(cornerRadius: 20, style: .continuous)
                            .strokeBorder(Color.accentColor.opacity(0.55), style: StrokeStyle(lineWidth: 2, dash: [8, 6]))
                            .background(Color.accentColor.opacity(0.06), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                            .frame(maxWidth: .infinity, minHeight: 220)
                            .overlay {
                                VStack(spacing: 10) {
                                    Image(systemName: "camera.viewfinder").font(.system(size: 34))
                                    Text("Choose a reference image").font(.subheadline.weight(.semibold))
                                }
                                .foregroundStyle(Nyx.mist)
                            }
                    }
                }
            }
            .buttonStyle(.plain)

            if viewModel.previewData != nil {
                Button("Clear", role: .destructive) { viewModel.reset() }
                    .font(.footnote)
            }
        }
        .padding(.horizontal, 16)
    }
}
