import SwiftUI

/// A `nyxframe://` (or pasted site) link, parsed by the Rust core
/// (`parseDeepLink`), shown over whatever is on screen.
struct LinkTarget: Identifiable {
    let id = UUID()
    let link: DeepLink
}

struct LinkDestination: View {
    let link: DeepLink

    var body: some View {
        switch link {
        case let .media(id, start, _):
            MediaDetailView(mediaId: Int(id), startAt: start)
        case let .party(code):
            PartyLinkView(code: code)
        case let .user(username):
            ProfileView(username: username)
        case .search:
            SearchView()
        case let .collection(id):
            CollectionDetailView(collectionId: Int(id))
        }
    }
}

/// An invite: find the room's video, then open it in the party.
private struct PartyLinkView: View {
    let code: String
    @State private var media: Int?
    @State private var problem: String?

    var body: some View {
        Group {
            if let media {
                MediaDetailView(mediaId: media, partyCode: code)
            } else if let problem {
                NyxEmptyState(title: "Can't join \(code)", systemImage: "person.3", hint: problem)
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .nyxScreen()
        .task {
            do {
                media = Int(try await NyxCoreBridge.shared.partyMedia(code: code))
            } catch {
                problem = error.coreMessage
            }
        }
    }
}
