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
- Uploads pause with a clear message when the server is running low on storage, instead of failing part-way; nothing half-saved is left behind.
- Each account now has 10 GB of upload storage; an upload that would go past it is refused with how much room the account uses. Admins can give one account more, less or no limit from its page in the admin panel, and the Storage tab shows each large account's share of its limit.
- The upload page shows how much of your storage you're using and how much is left.
- The Apps page has a "Lumisound on Discord" section with the Windows, macOS and Linux downloads of the desktop companion.

### Changed
- The developer name in AltStore and SideStore is now Voxellic, for Nyxframe and the other apps in the Xenus Apps source.
- On iPhone, iPad, Apple TV and Safari, videos that have the more efficient HEVC version now play it by default: the same picture with about 40% less data.
- Videos keep playing smoothly when many people watch at once: a video nobody is watching any more gives way to one someone just opened, and full-quality streams no longer hog the drives.
- Videos tell players exactly which formats they use, so each device picks a version it can play straight away.
- The server only prepares lower qualities ahead of time for recent or recently watched videos, and clears the least recently watched ones first when a drive fills up.
- Home, Browse, categories and the feeds load faster, especially deep into infinite scroll and the Trending sort (the server now picks a page's posts before gathering their details).
- Thumbnails people look at often stay in the server's memory instead of being read from disk again every half hour, so grids load faster while videos are streaming.
- The video player's extras (preview strip, captions, chapters) load a little sooner: their lookups now run at the same time.
- Frees about 9 GB on the media drive: leftover copies of originals that were byte-for-byte the same as the original are removed (checked byte by byte first; originals are never touched).
- Frees about 11 GB of video cache: old lower-quality versions that took as much space as the original video are made again, smaller, only when someone watches them.

### Fixed
- The AltStore/SideStore source and the Apps page showed an old logo for Lumisound; they now show its real app icon, and changed icons appear right away.
- Some qualities of a video stopped before the end, started part-way in, or skipped a moment: a quality now only counts as ready when the whole video is there, and the broken ones are repaired or made again.
- Opening a video right after another one could answer "the server is busy" for half a minute; it now starts within a few seconds.
- 360p and HEVC videos declared the wrong compatibility level, which strict players could refuse.
- Two finished video caches that a restart had left marked "in use" could never be cleaned up; they now are.
