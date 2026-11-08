# Nocturne Editorial — design system

The iOS app's visual language since v1.50 (2026-11-08): editorial gallery layout on a neon night palette. tvOS does not use these files.

## Files
- `ImageGallery/Sources/Views/Nyx/NyxTheme.swift` — tokens (`Nyx.*`), backdrop, starfield, surfaces and small components.
- `ImageGallery/Sources/Views/Nyx/Cinema.swift` — posters, rails, cover story, chart row, stats, pills, avatar, mosaic grid.

## Tokens
| Token | Use |
|---|---|
| `Nyx.skyTop` / `skyBottom` | Night gradient |
| `Nyx.glow` (violet) / `glowAlt` (magenta) | Backdrop glows, placeholders |
| `Nyx.panel` / `surface` | Cards, rows (`nyxGlass`, `nyxRow`) |
| `Nyx.ink` | Headline text |
| `Nyx.mist` / `dim` | Secondary / tertiary text |
| `Nyx.ember` (= `magenta`) | Second neon: kickers, alerts, unread badges |
| `Nyx.violet` | Default accent (when the viewer has none) |
| `Nyx.cyan` | Live / OK states |
| `Nyx.neon()` | Accent → magenta gradient for primary actions |
| `Nyx.display(size)` | Serif headline |
| `Nyx.eyebrow`, `Nyx.mono(size)` | Monospaced kickers and metadata |

## Components
- `NyxMasthead(kicker:title:subtitle:size:)` — top of every main screen; title ends in a neon full stop.
- `NyxIndexHeader(index:kicker:title:) { accessory }` — numbered section header ("01 — TRENDING").
- `NyxMosaic` / `NyxMediaGrid` — the post grid (mosaic on phone, uniform grid on iPad).
- `CinemaHero`, `CinemaRow`, `CinemaChartRow`, `CinemaPoster`, `CinemaGridCard`, `NyxMosaicTile`.
- `NyxSegmented`, `NyxChip`, `NyxTag`, `NyxRule`, `NyxOrb`, `NyxEmptyState`, `NyxWordmark`.
- Buttons: `NyxPrimaryButtonStyle`, `NyxSecondaryButtonStyle`, `CinemaPillStyle(prominent:active:)`.
- Forms: wrap sections with `.nyxRow()`, headers with `NyxFormHeader`, text fields with `NyxFieldStyle()`; screens with `.nyxScreen()`.

## Rules
- Number sections only when they have content, so an issue always counts 01, 02, 03 without gaps.
- Neon is for the one thing that matters on screen (primary action, selected item, live state); everything else stays ink/mist on indigo.
- No live blur per card while scrolling (cards use solid fills; only bars and the dock use material).

## To do
See `ios/TODO.md` → "Follow-ups from the redesign".
