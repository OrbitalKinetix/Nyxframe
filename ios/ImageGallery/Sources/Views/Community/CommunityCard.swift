import SwiftUI

/// "Our Discord server" card: icon, name, description, members online and
/// in total, and a Join button with the invite. All the data and wording
/// come from the Rust core (`communityInfo` / `communityRefresh`); this
/// view only lays it out.
struct CommunityCard: View {
    @State private var info: CommunityInfo = communityInfo()
    @Environment(\.openURL) private var openURL

    private let blurple = Color(red: 88 / 255, green: 101 / 255, blue: 242 / 255)

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 14) {
                icon
                VStack(alignment: .leading, spacing: 4) {
                    Text("OUR DISCORD SERVER")
                        .font(Nyx.eyebrow)
                        .tracking(1.6)
                        .foregroundStyle(blurple.opacity(0.95))
                    Text(info.name)
                        .font(Nyx.display(21))
                        .foregroundStyle(Nyx.ink)
                        .lineLimit(2)
                    if !info.description.isEmpty {
                        Text(info.description)
                            .font(.subheadline)
                            .foregroundStyle(Nyx.mist)
                            .lineLimit(3)
                    }
                }
            }
            if !info.onlineLabel.isEmpty || !info.membersLabel.isEmpty {
                HStack(spacing: 16) {
                    if !info.onlineLabel.isEmpty { stat(info.onlineLabel, dot: Color(red: 35 / 255, green: 165 / 255, blue: 90 / 255)) }
                    if !info.membersLabel.isEmpty { stat(info.membersLabel, dot: Nyx.dim) }
                }
            }
            Button {
                if let url = URL(string: info.inviteUrl) { openURL(url) }
            } label: {
                Label("Join the server", systemImage: "person.2.wave.2.fill")
                    .font(.headline)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 12)
                    .background(blurple, in: Capsule())
                    .foregroundStyle(.white)
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens the invite in Discord")
        }
        .padding(18)
        .background(
            LinearGradient(colors: [blurple.opacity(0.28), Nyx.panel], startPoint: .topLeading, endPoint: .bottomTrailing),
            in: RoundedRectangle(cornerRadius: Nyx.Radius.panel, style: .continuous)
        )
        .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.panel, style: .continuous).strokeBorder(blurple.opacity(0.35)))
        .task { info = await communityRefresh() }
        .accessibilityElement(children: .contain)
    }

    private var icon: some View {
        AsyncImage(url: info.iconUrl.flatMap(URL.init(string:))) { image in
            image.resizable().scaledToFill()
        } placeholder: {
            Text(info.initials).font(.title3.bold()).foregroundStyle(.white)
        }
        .frame(width: 60, height: 60)
        .background(blurple)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        .accessibilityHidden(true)
    }

    private func stat(_ text: String, dot: Color) -> some View {
        HStack(spacing: 6) {
            Circle().fill(dot).frame(width: 8, height: 8)
            Text(text).font(Nyx.mono(13, weight: .semibold)).foregroundStyle(Nyx.ink)
        }
    }
}
