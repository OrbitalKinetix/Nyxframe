import SwiftUI

/// Apple TV's "Our Discord server" card. A TV can't open the invite, so it
/// shows a QR code of it next to the server's name, description and live
/// counts (all from the Rust core).
struct TVCommunityCard: View {
    @State private var info: CommunityInfo = communityInfo()

    private let blurple = Color(red: 88 / 255, green: 101 / 255, blue: 242 / 255)

    var body: some View {
        Button {} label: {
            HStack(alignment: .center, spacing: 40) {
                AsyncImage(url: info.iconUrl.flatMap(URL.init(string:))) { image in
                    image.resizable().scaledToFill()
                } placeholder: {
                    Text(info.initials).font(.system(size: 44, weight: .heavy)).foregroundStyle(.white)
                }
                .frame(width: 150, height: 150)
                .background(blurple)
                .clipShape(Circle())
                .overlay(Circle().stroke(TVPrism.aurora, lineWidth: 4))
                VStack(alignment: .leading, spacing: 12) {
                    Text("OUR DISCORD SERVER").font(TVTheme.kicker).tracking(4).foregroundStyle(blurple)
                    Text(info.name).font(.system(size: 48, weight: .heavy)).lineLimit(2)
                    if !info.description.isEmpty {
                        Text(info.description).font(.callout).foregroundStyle(TVTheme.mist).lineLimit(3).frame(maxWidth: 950, alignment: .leading)
                    }
                    HStack(spacing: 30) {
                        if !info.onlineLabel.isEmpty { Label(info.onlineLabel, systemImage: "circle.fill").foregroundStyle(.green) }
                        if !info.membersLabel.isEmpty { Label(info.membersLabel, systemImage: "person.2.fill").foregroundStyle(TVTheme.mist) }
                    }
                    .font(.callout.weight(.semibold))
                    Text("Scan to join · \(info.inviteUrl.replacingOccurrences(of: "https://", with: ""))").font(.caption).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
                TVQRCodeView(text: info.inviteUrl, size: 230)
            }
            .padding(40)
            .background(LinearGradient(colors: [blurple.opacity(0.35), TVTheme.base.opacity(0.6)], startPoint: .leading, endPoint: .trailing), in: TVNotch(cut: 40))
        }
        .buttonStyle(TVPrismCardStyle())
        .task { info = await communityRefresh() }
        .accessibilityLabel("\(info.name). \(info.onlineLabel). Scan the code with your phone to join the Discord server.")
    }
}
