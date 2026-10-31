import SwiftUI

/// A horizontal row of posters.
struct SimilarMediaRail: View {
    let items: [MediaItem]

    var body: some View {
        if !items.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: 12) {
                    ForEach(items) { CinemaPoster(item: $0, width: 200) }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 8)
            }
        }
    }
}
