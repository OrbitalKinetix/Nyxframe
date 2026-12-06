# Nyxframe changelog

Every change to Nyxframe adds a line here **in the same commit**, under
**Unreleased** (newest first). When a release is published on GitHub, Aria
posts the lines added since the previous release of that platform to the
Nyxframe updates channel in Midnight Gravity Observatory, and a release notice
with where to get it in the releases channel. With no new lines she falls
back to the commit titles, so write them here.

- One line per change, written for users: what they will notice.
- Under `### Added`, `### Changed` or `### Fixed` (also `### Removed`, `### Security`).
- Limit a line to some platforms with a leading tag: `[iOS]`, `[tvOS]`
  (untagged = every platform of the app).
- Never reword or move a line once it has been released: Aria would post it again.

## Unreleased

### Added
- The Apps page has a "Lumisound on Discord" section with the Windows, macOS and Linux downloads of the desktop companion.

### Changed
- Home, Browse, categories and the feeds load faster, especially deep into infinite scroll and the Trending sort (the server now picks a page's posts before gathering their details).
- Thumbnails people look at often stay in the server's memory instead of being read from disk again every half hour, so grids load faster while videos are streaming.
- The video player's extras (preview strip, captions, chapters) load a little sooner: their lookups now run at the same time.
- Frees about 9 GB on the media drive: leftover copies of originals that were byte-for-byte the same as the original are removed (checked byte by byte first; originals are never touched).
- Frees about 11 GB of video cache: old lower-quality versions that took as much space as the original video are made again, smaller, only when someone watches them.

### Fixed
- Two finished video caches that a restart had left marked "in use" could never be cleaned up; they now are.
