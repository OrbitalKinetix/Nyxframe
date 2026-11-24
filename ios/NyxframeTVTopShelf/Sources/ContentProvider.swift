import Foundation
import TVServices

/// The Top Shelf: what Nyxframe shows on the Apple TV Home screen when the
/// app sits in the top row -- Continue Watching (with progress), Trending
/// and New Videos, each with Play and open actions. tvOS runs this as its
/// own tiny process, so it only reads the snapshot the app's Rust core
/// writes into the App Group (`refreshTopShelf`): no networking here.
final class ContentProvider: TVTopShelfContentProvider {
    private struct Snapshot: Decodable {
        struct Item: Decodable {
            let id: Int
            let title: String
            let image_url: String
            let progress: Double?
            let display_link: String
            let play_link: String
        }

        struct Section: Decodable {
            let title: String
            let items: [Item]
        }

        let sections: [Section]
    }

    override func loadTopShelfContent(completionHandler: @escaping (TVTopShelfContent?) -> Void) {
        let file = AppGroup.container
            .appendingPathComponent("TopShelf", isDirectory: true)
            .appendingPathComponent("topshelf.json")
        guard let data = try? Data(contentsOf: file),
              let snapshot = try? JSONDecoder().decode(Snapshot.self, from: data),
              !snapshot.sections.isEmpty
        else {
            // Nothing yet (never opened, or signed out with no network):
            // tvOS shows the static Top Shelf image.
            completionHandler(nil)
            return
        }
        let sections: [TVTopShelfItemCollection<TVTopShelfSectionedItem>] = snapshot.sections.map { section in
            let items = section.items.map { entry -> TVTopShelfSectionedItem in
                let item = TVTopShelfSectionedItem(identifier: String(entry.id))
                item.title = entry.title
                item.imageShape = .hdtv
                if let url = URL(string: entry.image_url) {
                    item.setImageURL(url, for: [.screenScale1x, .screenScale2x])
                }
                if let progress = entry.progress, progress > 0 {
                    item.playbackProgress = progress
                }
                if let url = URL(string: entry.display_link) { item.displayAction = TVTopShelfAction(url: url) }
                if let url = URL(string: entry.play_link) { item.playAction = TVTopShelfAction(url: url) }
                return item
            }
            let collection = TVTopShelfItemCollection(items: items)
            collection.title = section.title
            return collection
        }
        completionHandler(TVTopShelfSectionedContent(sections: sections))
    }
}
