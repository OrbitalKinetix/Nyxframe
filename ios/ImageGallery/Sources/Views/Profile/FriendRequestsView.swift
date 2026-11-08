import SwiftUI

struct FriendRequestsView: View {
    @StateObject private var viewModel = FriendRequestsViewModel()

    var body: some View {
        List {
            Group {
                Section {
                    ForEach(viewModel.incoming) { request in
                        row(request) {
                            HStack {
                                Button("Accept") { Task { await viewModel.respond(request, action: "accept") } }
                                    .buttonStyle(CinemaPillStyle(prominent: true))
                                Button("Decline", role: .destructive) { Task { await viewModel.respond(request, action: "decline") } }
                            }
                        }
                    }
                    if viewModel.incoming.isEmpty && !viewModel.isLoading {
                        Text("No incoming requests").foregroundStyle(Nyx.mist)
                    }
                } header: { NyxFormHeader(title: "Incoming") }

                Section {
                    ForEach(viewModel.outgoing) { request in
                        row(request) {
                            Button("Cancel", role: .destructive) { Task { await viewModel.respond(request, action: "cancel") } }
                        }
                    }
                    if viewModel.outgoing.isEmpty && !viewModel.isLoading {
                        Text("No pending requests").foregroundStyle(Nyx.mist)
                    }
                } header: { NyxFormHeader(title: "Outgoing") }

                if let errorMessage = viewModel.errorMessage {
                    Text(errorMessage).foregroundStyle(Nyx.ember)
                }
            }
            .nyxRow()
        }
        .navigationTitle("Friend Requests")
        .nyxScreen()
        .refreshable { await viewModel.load() }
        .task { await viewModel.load() }
        .overlay {
            if viewModel.isLoading && viewModel.incoming.isEmpty && viewModel.outgoing.isEmpty {
                ProgressView()
            }
        }
    }

    @ViewBuilder
    private func row(_ request: FriendRequestItem, @ViewBuilder actions: () -> some View) -> some View {
        HStack {
            if let user = request.user {
                NavigationLink(destination: ProfileView(username: user.username)) {
                    HStack(spacing: 12) {
                        CinemaAvatar(url: user.avatarUrl, name: user.displayName ?? user.username, size: 42, ring: true)
                        VStack(alignment: .leading, spacing: 3) {
                            Text(user.displayName ?? user.username)
                                .font(.system(size: 16, weight: .semibold, design: .serif))
                                .foregroundStyle(Nyx.ink)
                            Text("@\(user.username)").font(Nyx.mono(11)).foregroundStyle(Nyx.mist)
                        }
                    }
                }
            }
            Spacer()
            actions()
        }
        .disabled(viewModel.busyId == request.id)
    }
}
