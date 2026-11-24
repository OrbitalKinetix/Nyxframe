import SwiftUI

/// Signs in an Apple TV as this account: type the code the TV shows. The
/// approval is the Rust core's (`deviceLinkApprove`); the TV picks up its
/// session on its next poll. (Scanning the TV's QR code with the Camera
/// opens the same step on the website.)
struct LinkTVView: View {
    @State private var code = ""
    @State private var working = false
    @State private var linkedDevice: String?
    @State private var problem: String?
    @FocusState private var focused: Bool

    var body: some View {
        Form {
            Section {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Open Nyxframe on your Apple TV and choose Sign In. Enter the code it shows here.")
                        .font(.subheadline)
                        .foregroundStyle(Nyx.mist)
                    TextField("ABCD-2345", text: $code)
                        .font(.system(size: 30, weight: .bold, design: .monospaced))
                        .multilineTextAlignment(.center)
                        .textInputAutocapitalization(.characters)
                        .autocorrectionDisabled()
                        .focused($focused)
                        .onSubmit(approve)
                }
                .padding(.vertical, 6)
            } header: { NyxFormHeader(title: "Code from your TV") }

            Section {
                Button(action: approve) {
                    if working {
                        ProgressView().tint(.white)
                    } else {
                        Text("Sign In the TV").frame(maxWidth: .infinity)
                    }
                }
                .buttonStyle(NyxPrimaryButtonStyle())
                .disabled(working || code.filter { $0.isLetter || $0.isNumber }.count != 8)
            }
            .listRowBackground(Color.clear)

            if let linkedDevice {
                Section {
                    Label("Your \(linkedDevice) is signing in now.", systemImage: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                }
            } else if let problem {
                Section {
                    Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                }
            }

            Section {
                Text("Only enter a code shown on your own TV: it signs that TV in to your account.")
                    .font(.footnote)
                    .foregroundStyle(Nyx.dim)
            }
        }
        .nyxScreen()
        .navigationTitle("Sign in an Apple TV")
        .onAppear { focused = true }
    }

    private func approve() {
        guard !working else { return }
        working = true
        problem = nil
        linkedDevice = nil
        let entered = code
        Task {
            defer { working = false }
            do {
                linkedDevice = try await NyxCoreBridge.shared.deviceLinkApprove(code: entered)
                code = ""
            } catch {
                problem = error.coreMessage
            }
        }
    }
}
