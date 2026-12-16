import SwiftUI

/// Presented as a sheet whenever the viewer hits 18+-gated content, or from
/// Settings. On iOS 26+ it offers Apple's age range check first (the Apple
/// Account's age, set by a parent for children or confirmed by card/ID);
/// the birthdate form stays as the fallback. Both go through the Rust core
/// (`verifyAgeApple` / `verifyAgeBirthdate`).
struct AgeVerificationView: View {
    @EnvironmentObject private var session: SessionStore
    @Environment(\.dismiss) private var dismiss

    /// Nobody can pick a birthdate more recent than this — the DatePicker's
    /// own range enforces the 18+ requirement instead of relying solely on
    /// the backend to reject an underage date after a round trip.
    private static let latestEligibleBirthdate = Calendar.current.date(byAdding: .year, value: -18, to: Date()) ?? Date()

    @State private var birthdate = AgeVerificationView.latestEligibleBirthdate
    @State private var confirmOver18 = false
    @State private var isLoading = false
    @State private var errorMessage: String?
    @State private var appleBusy = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("18+").font(Nyx.display(56)).foregroundStyle(Nyx.neon()).nyxGlow(.accentColor, radius: 16)
                        Text("Some posts are for adults only. Confirm your birthdate once to see them.")
                            .font(.system(size: 15, design: .serif))
                            .italic()
                            .foregroundStyle(Nyx.mist)
                    }
                    .padding(.vertical, 6)
                }
                .listRowBackground(Color.clear)
                Group {
                    if AppleAgeCheck.isAvailable {
                        Section {
                            Button {
                                Task { await verifyWithApple() }
                            } label: {
                                if appleBusy {
                                    ProgressView().frame(maxWidth: .infinity)
                                } else {
                                    Label("Verify with Apple", systemImage: "apple.logo").frame(maxWidth: .infinity)
                                }
                            }
                            .buttonStyle(NyxPrimaryButtonStyle())
                            .disabled(appleBusy || isLoading)
                        } footer: {
                            Text("Uses the age on your Apple Account. Nyxframe only learns whether you're 18 or older.")
                        }
                        .listRowBackground(Color.clear)
                    }

                    Section {
                        DatePicker(
                            "Birthdate",
                            selection: $birthdate,
                            in: ...Self.latestEligibleBirthdate,
                            displayedComponents: .date
                        )
                        Toggle("I am 18 years of age or older", isOn: $confirmOver18)
                    }

                    if let errorMessage {
                        Section {
                            Text(errorMessage).foregroundStyle(Nyx.ember)
                        }
                    }

                    Section {
                        Button {
                            Task { await verify() }
                        } label: {
                            if isLoading {
                                ProgressView()
                            } else {
                                Text("Verify Age").frame(maxWidth: .infinity)
                            }
                        }
                        .buttonStyle(NyxPrimaryButtonStyle())
                        .disabled(!confirmOver18 || isLoading || appleBusy || birthdate > Self.latestEligibleBirthdate)
                    }
                    .listRowBackground(Color.clear)
                }
                .nyxRow()
            }
            .navigationTitle("Age verification")
            .navigationBarTitleDisplayMode(.inline)
            .nyxScreen()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
            }
        }
    }

    private func verify() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        let day = Calendar.current.dateComponents([.year, .month, .day], from: birthdate)
        do {
            let json = try await NyxCoreBridge.shared.verifyAgeBirthdate(year: Int32(day.year ?? 0), month: UInt32(day.month ?? 0), day: UInt32(day.day ?? 0))
            finish(json)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func verifyWithApple() async {
        appleBusy = true
        errorMessage = nil
        defer { appleBusy = false }
        do {
            switch try await AppleAgeCheck.ask() {
            case .declined:
                errorMessage = "You chose not to share your age range. You can use your birthdate instead."
            case .shared(let range):
                finish(try await NyxCoreBridge.shared.verifyAgeApple(range: range))
            }
        } catch {
            errorMessage = error.localizedDescription
            // An "under 18" answer turns 18+ off on the server; show that here too.
            if let user = try? await GalleryAPIClient.shared.me() { session.setCurrentUser(user) }
        }
    }

    private func finish(_ json: String) {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        if let user = try? decoder.decode(GalleryUser.self, from: Data(json.utf8)) {
            session.setCurrentUser(user)
        }
        dismiss()
    }
}
