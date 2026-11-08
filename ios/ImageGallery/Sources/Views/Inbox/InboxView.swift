import SwiftUI

/// Notifications and messages in one place. Both answer the same
/// question -- "what happened while I was away?" -- and splitting them
/// across a tab and a toolbar bell (as before) meant checking two places
/// to answer it.
struct InboxView: View {
    enum Segment: String, CaseIterable, Identifiable {
        case activity
        case messages

        var id: String { rawValue }
        var title: String { self == .activity ? "Activity" : "Messages" }
        var icon: String { self == .activity ? "bell" : "bubble.left.and.bubble.right" }
    }

    @Binding var segment: Segment
    @EnvironmentObject private var unreadCounts: UnreadCountsService
    @Namespace private var selectionNamespace

    var body: some View {
        Group {
            switch segment {
            case .activity: NotificationsView()
            case .messages: MessagesView()
            }
        }
        // An inset (not a VStack sibling) so the list stays the screen's
        // primary scroll view and the large title still collapses.
        .safeAreaInset(edge: .top, spacing: 0) { segmentBar }
        .navigationTitle("")
        .navigationBarTitleDisplayMode(.inline)
    }

    /// Compact masthead + two mono tabs with a neon underline.
    private var segmentBar: some View {
        VStack(alignment: .leading, spacing: 12) {
            NyxMasthead(kicker: "Correspondence", title: "Inbox", size: 34)
            HStack(spacing: 22) {
                ForEach(Segment.allCases) { value in
                    let isSelected = segment == value
                    let count = value == .activity ? unreadCounts.notifications : unreadCounts.messages
                    Button {
                        Haptics.light()
                        withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { segment = value }
                    } label: {
                        VStack(alignment: .leading, spacing: 6) {
                            HStack(spacing: 6) {
                                Text(value.title.uppercased())
                                    .font(Nyx.mono(12, weight: isSelected ? .bold : .medium))
                                    .tracking(1.2)
                                if count > 0 {
                                    Text("\(count)")
                                        .font(Nyx.mono(9, weight: .bold))
                                        .padding(.horizontal, 5)
                                        .padding(.vertical, 1)
                                        .background(Capsule().fill(Nyx.ember))
                                        .foregroundStyle(.white)
                                }
                            }
                            .foregroundStyle(isSelected ? Nyx.ink : Nyx.dim)
                            ZStack(alignment: .leading) {
                                Rectangle().fill(Color.clear).frame(height: 2)
                                if isSelected {
                                    Capsule()
                                        .fill(Nyx.neon())
                                        .frame(height: 2)
                                        .nyxGlow(.accentColor, radius: 6)
                                        .matchedGeometryEffect(id: "segment", in: selectionNamespace)
                                }
                            }
                        }
                        .fixedSize()
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }
                Spacer()
            }
            .padding(.horizontal, 20)
        }
        .padding(.top, 4)
        .padding(.bottom, 10)
        .background(Nyx.skyTop.opacity(0.92).background(.ultraThinMaterial).ignoresSafeArea(edges: .top))
        .overlay(alignment: .bottom) { Rectangle().fill(Nyx.hairline).frame(height: 1) }
    }
}
