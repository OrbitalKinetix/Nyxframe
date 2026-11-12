import SwiftUI

/// Signed-out entry, like the website's sign-in page: the wordmark over an
/// ember glow and one card that swaps between sign in and create account.
struct AuthContainerView: View {
    @EnvironmentObject private var session: SessionStore
    @State private var showingRegister = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 28) {
                    brandMark
                        .padding(.top, 48)

                    if let lastError = session.lastError {
                        // Explains *why* the app dropped back to login --
                        // most commonly an expired session, but also the
                        // only place a suspended account's ban reason/
                        // expiry actually surfaces.
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: "exclamationmark.octagon.fill").foregroundStyle(Color.accentColor)
                            Text(lastError).font(.footnote)
                            Spacer(minLength: 0)
                            Button {
                                session.lastError = nil
                            } label: {
                                Image(systemName: "xmark.circle.fill").foregroundStyle(Nyx.mist)
                            }
                            .accessibilityLabel("Dismiss")
                        }
                        .padding(14)
                        .nyxGlass(radius: 18)
                    }

                    Group {
                        if showingRegister {
                            RegisterView(showingRegister: $showingRegister)
                                .transition(.asymmetric(insertion: .move(edge: .trailing), removal: .move(edge: .leading)).combined(with: .opacity))
                        } else {
                            LoginView(showingRegister: $showingRegister)
                                .transition(.asymmetric(insertion: .move(edge: .leading), removal: .move(edge: .trailing)).combined(with: .opacity))
                        }
                    }
                    .animation(.spring(response: 0.45, dampingFraction: 0.85), value: showingRegister)

                    NavigationLink {
                        BackendSettingsView()
                    } label: {
                        Label("SERVER SETTINGS", systemImage: "server.rack")
                            .font(Nyx.mono(10, weight: .semibold))
                            .tracking(1)
                            .foregroundStyle(Nyx.mist)
                    }
                    .padding(.bottom, 32)
                }
                .padding(.horizontal, 20)
                .frame(maxWidth: 520)
                .frame(maxWidth: .infinity)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(
                ZStack {
                    NyxBackdrop(showsStars: false)
                    StarfieldView(density: 90)
                    RadialGradient(colors: [Color.accentColor.opacity(0.3), .clear], center: UnitPoint(x: 0.85, y: 0.02), startRadius: 10, endRadius: 520)
                }
                .ignoresSafeArea()
            )
            .toolbar(.hidden, for: .navigationBar)
        }
    }

    private var brandMark: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                Text("VOL. \(Calendar.current.component(.year, from: Date())) · \(Nyx.dateline())")
                    .font(Nyx.eyebrow)
                    .tracking(2)
                    .foregroundStyle(Nyx.mist)
                Rectangle().fill(Nyx.hairline).frame(height: 1)
            }
            NyxWordmark(size: 54)
                .nyxGlow(.accentColor, radius: 18)
            Text("A gallery of moving pictures and still ones — watch, collect and share.")
                .font(.system(size: 17, design: .serif))
                .italic()
                .foregroundStyle(Nyx.mist)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A glass text field with a leading glyph, used by the auth forms.
struct NyxField: View {
    let systemImage: String
    let placeholder: String
    @Binding var text: String
    var isSecure = false
    var contentType: UITextContentType?
    var keyboard: UIKeyboardType = .default

    private enum Input: Hashable { case masked, plain }
    @FocusState private var focus: Input?
    @State private var revealed = false

    private var masked: Bool { isSecure && !revealed }
    private var focused: Bool { focus != nil }
    private var visibleInput: Input { masked ? .masked : .plain }

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: systemImage)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(focused ? Color.accentColor : Nyx.mist)
                .frame(width: 20)
            // Both fields stay in the tree (one hidden) so switching between
            // hidden and shown password keeps focus and the typed text.
            ZStack {
                SecureField(placeholder, text: $text)
                    .textContentType(masked ? contentType : nil)
                    .opacity(masked ? 1 : 0)
                    .allowsHitTesting(masked)
                    .accessibilityHidden(!masked)
                    .focused($focus, equals: .masked)
                TextField(placeholder, text: $text)
                    .textContentType(masked ? nil : contentType)
                    .keyboardType(keyboard)
                    .opacity(masked ? 0 : 1)
                    .allowsHitTesting(!masked)
                    .accessibilityHidden(masked)
                    .focused($focus, equals: .plain)
            }
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .submitLabel(isSecure ? .go : .next)
            if isSecure {
                Button {
                    let wasFocused = focused
                    revealed.toggle()
                    if wasFocused { focus = visibleInput }
                    Haptics.light()
                } label: {
                    Image(systemName: revealed ? "eye.slash" : "eye")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(Nyx.mist)
                        .frame(width: 28, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(revealed ? "Hide password" : "Show password")
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 15)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(Nyx.skyTop.opacity(focused ? 0.8 : 0.6))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(focused ? AnyShapeStyle(Nyx.neon()) : AnyShapeStyle(Nyx.hairline), lineWidth: focused ? 1.5 : 1)
        )
        // The whole capsule is the touch target (not just the text line):
        // a tap anywhere focuses the field, with a haptic tick and the glow.
        .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .onTapGesture {
            if !focused {
                Haptics.light()
                focus = visibleInput
            }
        }
        .nyxGlow(.accentColor, radius: 10, active: focused)
        .animation(.easeOut(duration: 0.15), value: focused)
    }
}

/// Inline red notice inside an auth card.
struct NyxFormError: View {
    let message: String

    var body: some View {
        Label(message, systemImage: "exclamationmark.triangle.fill")
            .font(.footnote)
            .foregroundStyle(Nyx.ember)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
