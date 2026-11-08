import PhotosUI
import SwiftUI
import UIKit

/// The upload screen's file area: a big picker when nothing is chosen,
/// then the chosen file's preview with a strip of every file in a bulk
/// upload (tap one to fill in its details; a check marks the done ones).
struct MediaPickerHeroCard: View {
    @ObservedObject var viewModel: UploadViewModel
    @State private var showingFiles = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let file = viewModel.currentFile {
                preview(file)
                    .overlay(alignment: .bottomTrailing) { addMenu.padding(10) }
                if viewModel.isBulk { strip }
            } else {
                PhotosPicker(selection: $viewModel.pickerItems, maxSelectionCount: UploadViewModel.maxFiles, matching: .any(of: [.images, .videos]), preferredItemEncoding: .compatible) {
                    emptyCard
                }
                .buttonStyle(.plain)
                Button { showingFiles = true } label: {
                    Label("Choose from Files", systemImage: "folder")
                        .font(.subheadline.weight(.semibold))
                }
                .buttonStyle(.bordered)
            }
        }
        .disabled(viewModel.isLoadingFiles)
        .overlay {
            if viewModel.isLoadingFiles { ProgressView().controlSize(.large) }
        }
        .fileImporter(isPresented: $showingFiles, allowedContentTypes: [.image, .movie], allowsMultipleSelection: true) { result in
            if case .success(let urls) = result { viewModel.importFiles(urls) }
        }
    }

    private var addMenu: some View {
        Menu {
            PhotosPicker(selection: $viewModel.pickerItems, maxSelectionCount: UploadViewModel.maxFiles, matching: .any(of: [.images, .videos]), preferredItemEncoding: .compatible) {
                Label("Add from Photos", systemImage: "photo.on.rectangle")
            }
            Button { showingFiles = true } label: { Label("Add from Files", systemImage: "folder") }
            Button(role: .destructive) { viewModel.remove(viewModel.current) } label: {
                Label(viewModel.isBulk ? "Remove this file" : "Remove", systemImage: "trash")
            }
        } label: {
            Label(viewModel.isBulk ? "\(viewModel.files.count) files" : "Change", systemImage: "plus.circle.fill")
                .font(.caption.weight(.semibold))
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(.ultraThinMaterial, in: Capsule())
        }
    }

    @ViewBuilder
    private func preview(_ file: PickedUpload) -> some View {
        Group {
            if let image = file.preview {
                Image(uiImage: image).resizable().scaledToFill()
            } else {
                Rectangle().fill(Color.secondary.opacity(0.12)).overlay {
                    VStack(spacing: 8) {
                        Image(systemName: file.isVideo ? "video.fill" : "photo").font(.system(size: 34))
                        Text(file.fileName).font(.subheadline.weight(.semibold)).lineLimit(1).padding(.horizontal)
                    }
                    .foregroundStyle(.secondary)
                }
            }
        }
        .frame(maxWidth: .infinity, minHeight: 220, maxHeight: 220)
        .clipped()
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
    }

    private var strip: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("File \(viewModel.current + 1) of \(viewModel.files.count) · \(viewModel.filledCount) ready")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(Array(viewModel.files.enumerated()), id: \.element.id) { index, file in
                        Button { viewModel.select(index) } label: { chip(file, index: index) }
                            .buttonStyle(.plain)
                    }
                }
                .padding(.vertical, 2)
            }
        }
    }

    private func chip(_ file: PickedUpload, index: Int) -> some View {
        ZStack(alignment: .topTrailing) {
            Group {
                if let image = file.preview {
                    Image(uiImage: image).resizable().scaledToFill()
                } else {
                    Rectangle().fill(Color.secondary.opacity(0.15))
                        .overlay(Image(systemName: file.isVideo ? "video.fill" : "photo").foregroundStyle(.secondary))
                }
            }
            .frame(width: 58, height: 58)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(index == viewModel.current ? Color.accentColor : .clear, lineWidth: 3)
            )
            if viewModel.isFilled(index) {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 16, weight: .bold))
                    .foregroundStyle(Color.white, Color.green)
                    .offset(x: 5, y: -5)
            }
        }
        .accessibilityLabel("File \(index + 1)\(viewModel.isFilled(index) ? ", ready" : "")")
    }

    private var emptyCard: some View {
        RoundedRectangle(cornerRadius: 20, style: .continuous)
            .strokeBorder(Color.secondary.opacity(0.4), style: StrokeStyle(lineWidth: 2, dash: [8, 6]))
            .background(Color.secondary.opacity(0.05), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
            .frame(maxWidth: .infinity, minHeight: 220, maxHeight: 220)
            .overlay {
                VStack(spacing: 10) {
                    Image(systemName: "plus.square.on.square").font(.system(size: 34))
                    Text("Choose photos or videos").font(.subheadline.weight(.semibold))
                    Text("Pick several to upload them together").font(.caption)
                }
                .foregroundStyle(.secondary)
            }
    }
}
