import SwiftUI

struct ReportSheet: View {
    @ObservedObject var viewModel: MediaDetailViewModel
    @Environment(\.dismiss) private var dismiss

    @State private var reason = ""
    @State private var details = ""
    @State private var isSubmitting = false

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    Section {
                        TextField("Reason", text: $reason)
                    } header: { NyxFormHeader(title: "Reason") }
                    Section {
                        TextField("Details (optional)", text: $details, axis: .vertical)
                            .lineLimit(3...6)
                    } header: { NyxFormHeader(title: "Details") }
                    if let errorMessage = viewModel.errorMessage {
                        Section {
                            Text(errorMessage).foregroundStyle(Nyx.ember)
                        }
                    }
                }
                .nyxRow()
            }
            .navigationTitle("Report")
            .nyxScreen()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Send") {
                        isSubmitting = true
                        Task {
                            let success = await viewModel.report(reason: reason, details: details.isEmpty ? nil : details)
                            isSubmitting = false
                            if success { dismiss() }
                        }
                    }
                    .disabled(reason.trimmingCharacters(in: .whitespaces).isEmpty || isSubmitting)
                }
            }
        }
    }
}
