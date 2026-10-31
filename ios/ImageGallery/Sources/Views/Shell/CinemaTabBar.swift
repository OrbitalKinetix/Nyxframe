import SwiftUI

/// The app's bottom bar, the same shape as the website's phone tab bar:
/// a flat dark strip with Home, Watch, a raised Upload button, Inbox and
/// Library. "You" lives behind the avatar in the Home header, like the
/// account menu on the website.
struct CinemaTabBar: View {
    let selection: AppTab
    let inboxBadge: Int
    let onSelect: (AppTab) -> Void
    let onCreate: () -> Void

    var body: some View {
        HStack(spacing: 0) {
            item(.home)
            item(.explore)
            create
            item(.inbox, badge: inboxBadge)
            item(.library)
        }
        .padding(.top, 8)
        .padding(.bottom, 2)
        .background(
            Rectangle()
                .fill(Nyx.skyTop.opacity(0.96))
                .overlay(alignment: .top) { Rectangle().fill(Nyx.hairline).frame(height: 1) }
                .ignoresSafeArea(edges: .bottom)
        )
    }

    private func item(_ tab: AppTab, badge: Int = 0) -> some View {
        let on = selection == tab
        return Button { onSelect(tab) } label: {
            VStack(spacing: 3) {
                Image(systemName: on ? tab.selectedIcon : tab.icon)
                    .font(.system(size: 20, weight: on ? .semibold : .regular))
                    .frame(height: 24)
                    .overlay(alignment: .topTrailing) {
                        if badge > 0 {
                            Text(badge > 9 ? "9+" : "\(badge)")
                                .font(.system(size: 10, weight: .bold))
                                .foregroundStyle(.white)
                                .padding(.horizontal, 4)
                                .frame(minWidth: 16, minHeight: 16)
                                .background(Color.accentColor, in: Capsule())
                                .offset(x: 10, y: -6)
                        }
                    }
                Text(tab.title).font(.system(size: 10, weight: .medium))
            }
            .foregroundStyle(on ? Color.primary : Nyx.mist)
            .frame(maxWidth: .infinity)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(tab.title)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private var create: some View {
        Button(action: onCreate) {
            Image(systemName: "plus")
                .font(.system(size: 20, weight: .bold))
                .foregroundStyle(.white)
                .frame(width: 46, height: 46)
                .background(Color.accentColor, in: Circle())
        }
        .buttonStyle(NyxPressStyle(scale: 0.9))
        .frame(maxWidth: .infinity)
        .accessibilityLabel("Upload")
    }
}
