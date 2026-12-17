import SwiftUI

/// Your uploads of the last day, with Retry on failed ones (the data and
/// the retry come from the Rust core: `uploadJobs`, `retryUploadJob`).
struct RecentUploadsSheet: View {
    @ObservedObject var viewModel: UploadViewModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                if viewModel.recentJobs.isEmpty {
                    Text("No uploads in the last day.").foregroundStyle(.secondary)
                }
                ForEach(viewModel.recentJobs, id: \.id) { job in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(job.title ?? job.filename).lineLimit(1)
                            Text(statusText(job)).font(.caption).foregroundStyle(job.status == "error" ? .red : .secondary).lineLimit(2)
                        }
                        Spacer()
                        if job.canRetry {
                            Button("Retry") { Task { await viewModel.retry(job) } }
                                .buttonStyle(.bordered)
                        }
                    }
                }
            }
            .navigationTitle("Recent uploads")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .refreshable { await viewModel.loadRecentJobs() }
            .task { await viewModel.loadRecentJobs() }
        }
    }

    private func statusText(_ job: UploadJob) -> String {
        switch job.status {
        case "done": return "Posted"
        case "error": return job.detail.isEmpty ? "Failed" : job.detail
        default: return job.stage.isEmpty ? "Processing" : job.stage.capitalized
        }
    }
}
