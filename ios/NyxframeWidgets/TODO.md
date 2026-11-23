# NyxframeWidgets — to do

The iOS widget extension (WidgetKit / ActivityKit: SwiftUI is the only API, so this stays Swift and only draws).
Data comes from the app's Rust core (`rust/core/src/widget.rs` writes `widget.json` + posters into the App Group);
the Live Activity state comes from `ImageGallery/Sources/Services/UploadActivityController.swift`.

- [x] Shelf widget: small (poster), medium (3), large (two sections), lock-screen rectangular (2026-11-22)
- [x] Upload Live Activity: Lock Screen + Dynamic Island (2026-11-22)
- [ ] First CI build + a device check (sideloaded: App Group suffix handled by AppGroup.swift)
- [ ] Optional: a configurable widget (pick Continue watching / Following / Trending) via AppIntents (iOS 17)
