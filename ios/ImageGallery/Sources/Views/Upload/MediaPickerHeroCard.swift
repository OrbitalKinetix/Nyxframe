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
                .buttonStyle(CinemaPillStyle())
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
                .font(Nyx.mono(11, weight: .bold))
                .padding(.horizontal, 12)
                .padding(.vertical, 7)
                .background(Capsule().fill(Nyx.skyTop.opacity(0.6)).background(.ultraThinMaterial, in: Capsule()))
                .overlay(Capsule().strokeBorder(Color.white.opacity(0.18)))
                .foregroundStyle(Nyx.ink)
        }
    }

    @ViewBuilder
    private func preview(_ file: PickedUpload) -> some View {
        Group {
            if let image = file.preview {
                Image(uiImage: image).resizable().scaledToFill()
            } else {
                Rectangle().fill(Color.white.opacity(0.06)).overlay {
                    VStack(spacing: 8) {
                        Image(systemName: file.isVideo ? "video.fill" : "photo").font(.system(size: 34))
                        Text(file.fileName).font(.subheadline.weight(.semibold)).lineLimit(1).padding(.horizontal)
                    }
                    .foregroundStyle(Nyx.mist)
                }
            }
        }
        .frame(maxWidth: .infinity, minHeight: 260, maxHeight: 260)
        .clipped()
        .clipShape(RoundedRectangle(cornerRadius: Nyx.Radius.hero, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.hero, style: .continuous).strokeBorder(Nyx.neon(), lineWidth: 1.2).opacity(0.7))
        .shadow(color: Color.accentColor.opacity(0.25), radius: 20, x: 0, y: 10)
    }

    private var strip: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("FILE \(Nyx.index(viewModel.current + 1)) / \(Nyx.index(viewModel.files.count)) · \(viewModel.filledCount) READY")
                .font(Nyx.mono(10, weight: .bold))
                .foregroundStyle(Nyx.mist)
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
                    Rectangle().fill(Color.white.opacity(0.06))
                        .overlay(Image(systemName: file.isVideo ? "video.fill" : "photo").foregroundStyle(Nyx.mist))
                }
            }
            .frame(width: 58, height: 58)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(index == viewModel.current ? Color.accentColor : Nyx.hairline, lineWidth: index == viewModel.current ? 2.5 : 1)
            )
            .nyxGlow(.accentColor, radius: 8, active: index == viewModel.current)
            if viewModel.isFilled(index) {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 16, weight: .bold))
                    .foregroundStyle(Color.white, Nyx.cyan)
                    .offset(x: 5, y: -5)
            }
        }
        .accessibilityLabel("File \(index + 1)\(viewModel.isFilled(index) ? ", ready" : "")")
    }

    private var emptyCard: some View {
        RoundedRectangle(cornerRadius: Nyx.Radius.hero, style: .continuous)
            .strokeBorder(Color.accentColor.opacity(0.6), style: StrokeStyle(lineWidth: 1.5, dash: [8, 6]))
            .background(
                RoundedRectangle(cornerRadius: Nyx.Radius.hero, style: .continuous)
                    .fill(RadialGradient(colors: [Color.accentColor.opacity(0.18), Nyx.panel.opacity(0.4)], center: .center, startRadius: 10, endRadius: 220))
            )
            .frame(maxWidth: .infinity, minHeight: 260, maxHeight: 260)
            .overlay {
                VStack(spacing: 12) {
                    Image(systemName: "plus")
                        .font(.system(size: 26, weight: .bold))
                        .foregroundStyle(.white)
                        .frame(width: 64, height: 64)
                        .background(Circle().fill(Nyx.neon()))
                        .nyxGlow(.accentColor, radius: 18)
                    Text("Choose photos or videos").font(Nyx.display(22)).foregroundStyle(Nyx.ink)
                    Text("PICK SEVERAL TO UPLOAD THEM TOGETHER").font(Nyx.mono(10)).tracking(1).foregroundStyle(Nyx.mist)
                }
            }
    }
}
