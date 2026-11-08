import SwiftUI

struct NewGroupThreadView: View {
    @StateObject private var viewModel = NewGroupThreadViewModel()
    @Environment(\.dismiss) private var dismiss
    var onCreated: (GroupThread) -> Void

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    Section {
                        TextField("Name", text: $viewModel.name)
                    } header: { NyxFormHeader(title: "Group name (optional)") }

                    if !viewModel.selectedMembers.isEmpty {
                        Section {
                            ForEach(viewModel.selectedMembers) { user in
                                HStack {
                                    Text(user.displayName ?? user.username)
                                    Spacer()
                                    Button {
                                        viewModel.toggle(user)
                                    } label: {
                                        Image(systemName: "xmark.circle.fill")
                                    }
                                    .accessibilityLabel("Remove \(user.displayName ?? user.username)")
                                }
                            }
                        } header: { NyxFormHeader(title: "Selected") }
                    }

                    Section {
                        TextField("Search users", text: $viewModel.query)
                            .onChange(of: viewModel.query) { _ in
                                Task { await viewModel.search() }
                            }
                        ForEach(viewModel.searchResults) { user in
                            Button {
                                viewModel.toggle(user)
                            } label: {
                                HStack {
                                    Text(user.displayName ?? user.username)
                                    Spacer()
                                    if viewModel.isSelected(user) {
                                        Image(systemName: "checkmark")
                                    }
                                }
                            }
                            .foregroundStyle(.primary)
                        }
                    } header: { NyxFormHeader(title: "Add members") }

                    if let errorMessage = viewModel.errorMessage {
                        Section {
                            Text(errorMessage).foregroundStyle(Nyx.ember)
                        }
                    }
                }
                .nyxRow()
            }
            .navigationTitle("New Group")
            .nyxScreen()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Create") {
                        Task { await viewModel.create() }
                    }
                    .disabled(viewModel.selectedMembers.isEmpty || viewModel.isCreating)
                }
            }
            .onChange(of: viewModel.createdThread?.id) { newValue in
                if let thread = viewModel.createdThread, newValue != nil {
                    onCreated(thread)
                    dismiss()
                }
            }
        }
    }
}
