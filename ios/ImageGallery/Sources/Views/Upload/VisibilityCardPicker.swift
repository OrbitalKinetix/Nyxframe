import SwiftUI

/// Three tappable icon-cards replacing the plain segmented `Picker` — same
/// visibility values ("public"/"unlisted"/"private") `UploadViewModel`
/// already sends, just a more legible presentation than three bare labels.
struct VisibilityCardPicker: View {
    @Binding var visibility: String

    private let options: [(value: String, label: String, icon: String)] = [
        ("public", "Public", "globe"),
        ("unlisted", "Unlisted", "eye.slash"),
        ("private", "Private", "lock.fill"),
    ]

    var body: some View {
        HStack(spacing: 8) {
            ForEach(options, id: \.value) { option in
                let isSelected = visibility == option.value
                Button {
                    visibility = option.value
                } label: {
                    VStack(spacing: 8) {
                        Image(systemName: option.icon).font(.system(size: 18, weight: .semibold))
                        Text(option.label.uppercased()).font(Nyx.mono(10, weight: .bold)).tracking(1)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 14)
                    .background(isSelected ? AnyShapeStyle(Nyx.neon()) : AnyShapeStyle(Color.white.opacity(0.04)), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(isSelected ? Color.white.opacity(0.25) : Nyx.hairline))
                    .foregroundStyle(isSelected ? Color.white : Nyx.mist)
                    .nyxGlow(.accentColor, radius: 10, active: isSelected)
                }
                .buttonStyle(.plain)
            }
        }
    }
}
