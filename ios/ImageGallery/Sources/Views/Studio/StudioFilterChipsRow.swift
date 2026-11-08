import SwiftUI

/// Pure view-layer filter — not a `StudioViewModel` property, since it only
/// narrows the already-loaded `items` locally rather than changing what's
/// fetched. Raw values match the backend's own visibility strings so
/// filtering is a direct `==` comparison, no separate label-mapping table.
enum StudioFilter: String, CaseIterable, Identifiable {
    case all
    case `public`
    case unlisted
    case `private`
    case deleted
    case scheduled

    var id: String { rawValue }

    var label: String {
        switch self {
        case .all: return "All"
        case .public: return "Public"
        case .unlisted: return "Unlisted"
        case .private: return "Private"
        case .deleted: return "Deleted"
        case .scheduled: return "Scheduled"
        }
    }
}

struct StudioFilterChipsRow: View {
    @Binding var selected: StudioFilter

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(StudioFilter.allCases) { filter in
                    NyxChip(title: filter.label, isSelected: selected == filter) {
                        Haptics.light()
                        selected = filter
                    }
                }
            }
        }
    }
}
