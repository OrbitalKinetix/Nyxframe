# .github — to do

## Done (2026-12-07) — Mac runner fallback across three pools
- Every macOS job (`release-ios.yml`, `ios-playback-check.yml`, `build-ios.yml`, `build-tvos.yml`) picks its runner by attempt:
  1 → `macos-latest` (macOS 26 arm64, the busiest pool), 2 → `macos-15` (arm64),
  3+ → `macos-15-intel`. Each label is its own pool, so a rerun lands somewhere else.
- Proven on Lumisound 2.0.0.86: the Intel fallback got Macs at once and built the iOS
  app and the tvOS/watchOS ports. actionlint is clean.
- No Mac within ~15 min (job queued, or cancelled with 0 steps): cancel and
  `gh run rerun <id>`; the rerun moves to the next pool. To skip straight to Intel,
  cancel→rerun twice. Reruns use the workflow file of the run's own commit.
- Every job selects the newest Xcode on the image, so all three images build.

## Open
- `macos-26-intel` exists too, but it isn't clear whether it's a standard (free) label
  or a larger runner; not used until checked.
