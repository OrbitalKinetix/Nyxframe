import SwiftUI

/// The floating dock: an indigo glass capsule over the page with Home,
/// Watch, a glowing Upload orb, Inbox and Library. The selected item
/// lights up in the accent with a neon underline; labels are monospaced
/// small caps. "You" lives behind the avatar in the Home masthead.
struct CinemaTabBar: View {
    let selection: AppTab
    let inboxBadge: Int
    let onSelect: (AppTab) -> Void
    let onCreate: () -> Void

    @Namespace private var glowNamespace

    var body: some View {
        HStack(spacing: 0) {
            item(.home)
            item(.explore)
            create
            item(.inbox, badge: inboxBadge)
            item(.library)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 8)
        .background(
            Capsule()
                .fill(Nyx.skyTop.opacity(0.72))
                .background(.ultraThinMaterial, in: Capsule())
        )
        .overlay(
            Capsule().strokeBorder(
                LinearGradient(colors: [Color.white.opacity(0.18), Color.accentColor.opacity(0.25), Color.white.opacity(0.05)], startPoint: .topLeading, endPoint: .bottomTrailing),
                lineWidth: 1
            )
        )
        .shadow(color: .black.opacity(0.5), radius: 20, x: 0, y: 10)
        .shadow(color: Color.accentColor.opacity(0.18), radius: 24, x: 0, y: 0)
        .padding(.horizontal, 18)
        .padding(.bottom, 6)
        .animation(.spring(response: 0.35, dampingFraction: 0.8), value: selection)
    }

    private func item(_ tab: AppTab, badge: Int = 0) -> some View {
        let on = selection == tab
        return Button { onSelect(tab) } label: {
            VStack(spacing: 4) {
                Image(systemName: on ? tab.selectedIcon : tab.icon)
                    .font(.system(size: 19, weight: on ? .semibold : .regular))
                    .frame(height: 22)
                    .foregroundStyle(on ? Color.accentColor : Nyx.mist)
                    .nyxGlow(.accentColor, radius: 8, active: on)
                    .overlay(alignment: .topTrailing) {
                        if badge > 0 {
                            Text(badge > 9 ? "9+" : "\(badge)")
                                .font(Nyx.mono(9, weight: .bold))
                                .foregroundStyle(.white)
                                .padding(.horizontal, 4)
                                .frame(minWidth: 16, minHeight: 16)
                                .background(Capsule().fill(Nyx.ember))
                                .nyxGlow(Nyx.ember, radius: 6)
                                .offset(x: 11, y: -6)
                        }
                    }
                Text(tab.title.uppercased())
                    .font(Nyx.mono(9, weight: on ? .bold : .medium))
                    .tracking(0.8)
                    .foregroundStyle(on ? Nyx.ink : Nyx.dim)
                ZStack {
                    if on {
                        Capsule()
                            .fill(Nyx.neon())
                            .frame(width: 16, height: 2)
                            .nyxGlow(.accentColor, radius: 6)
                            .matchedGeometryEffect(id: "dock-glow", in: glowNamespace)
                    }
                }
                .frame(height: 2)
            }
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
                .frame(width: 50, height: 50)
                .background(Circle().fill(Nyx.neon()))
                .overlay(Circle().strokeBorder(Color.white.opacity(0.3), lineWidth: 1))
                .nyxGlow(.accentColor, radius: 16)
        }
        .buttonStyle(NyxPressStyle(scale: 0.9))
        .frame(maxWidth: .infinity)
        .accessibilityLabel("Upload")
    }
}
