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
- [tvOS] Browse is now the Atlas: every category in a rail (A to Z with a letter index, or biggest first), and each one opens into its subcategories, shown as cover tiles you can jump into.
- [tvOS] Home is now Tonight: the picture at the top follows whatever you move to, with a greeting for the time of day, premieres counting down, what's on air on Channels, your queue and your pinned searches.
- [tvOS] Watch has moods: Fresh, Quick bites, Coffee break, One episode, Feature night and Crowd favourites, each filling the reel with the right videos.
- [tvOS] Trending is now The Chart: the top ten numbered with how each one moved since you last looked, a large preview of the one you're on, and the top creators on a podium.
- [tvOS] Library is now Your Shelf: Continue watching with how far you got, your queue, notes, liked, following and collections in a sidebar, and switching who's watching right there.
- Profiles: up to five people can share one account, each with their own Continue watching, queue, notes and recommendations. Kids profiles only show all-ages posts, and any profile can be locked with a PIN.
- Play queue: "Play next" and "Add to queue" on any video card; your queue plays before the usual recommendations.
- Skip intro, recap and credits: episodes of a series learn where their shared intro and credits are, and a Skip button appears there. With "Play next episode when credits start" on, the next one begins right away.
- Sponsor segments in imported YouTube videos are skipped automatically (with Undo); other SponsorBlock parts get a Skip button.
- Interactive transcript with "find in video": every line is clickable, and searching marks each moment a word is said on the progress bar.
- Videos without chapters get them automatically from what is said, marked "made automatically"; uploaders can edit them in Studio.
- Even volume: loud and quiet videos play at the same level. On the website, night mode also softens sudden loud parts.
- Smart speed skips through silences at 2.5x and tells you how much time it saved.
- Notes at a moment: press N (or "Add a note here" in the player) to leave yourself a private note; they show on the progress bar and in Library > Notes.
- Captions in other languages can be translated to English on request.
- Premieres: uploaders can schedule a video to premiere at a set time; viewers see a countdown, can ask to be reminded, and watch together when it starts.
- Nyx Channels: always-on themed channels (one per category plus Everything) that everyone sees at the same point, like TV.
- Audio only: listen to a video without downloading the picture.
- Hide & mute: "Not interested" on any card, and mute tags or creators you don't want to see; manage them in Settings > Hidden.
- Series pages list every episode in order.
- Video cards show how much you've watched (dimmed once finished on the website), and "Mark as watched" is one tap from a card's menu.
- Browse can filter by video length and hide videos you've watched.
- Saved searches can be pinned to Home as their own rows.
- Search suggests titles, tags and people as you type, finds what you meant despite typos, and offers related tags.
- Data saver: on cellular or a metered connection, videos start at 360p.
- [tvOS] Channels tab: tune in to a channel where it is right now.
- Uploads pause with a clear message when the server is running low on storage, instead of failing part-way; nothing half-saved is left behind.
- Each account now has 10 GB of upload storage; an upload that would go past it is refused with how much room the account uses. Admins can give one account more, less or no limit from its page in the admin panel, and the Storage tab shows each large account's share of its limit.
- The upload page shows how much of your storage you're using and how much is left.
- The Apps page has a "Lumisound on Discord" section with the Windows, macOS and Linux downloads of the desktop companion.

### Changed
- [tvOS] Browse's filters fit on one line: type, length, sort and 18+ are each one menu, and "Hide watched" leaves out what you've seen.
- Your speed, quality and caption choice are remembered per creator.
- The next video starts faster: it is fetched ahead while the current one is three quarters done.
- Going back keeps your place in long lists.
- On the website, hovering a video card scrubs through its preview frames, and J/K/Q/H move through, queue and hide cards from the keyboard.
- On a phone's browser, swipe up and down on the right of the video to change the volume.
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
- [tvOS] Browse (Atlas) no longer piles its letters and filters on top of each other: A to Z jumps are one "Jump to a letter" button, and each filter shows its name over its value without squeezing.
- The AltStore/SideStore source and the Apps page showed an old logo for Lumisound; they now show its real app icon, and changed icons appear right away.
- Some qualities of a video stopped before the end, started part-way in, or skipped a moment: a quality now only counts as ready when the whole video is there, and the broken ones are repaired or made again.
- Opening a video right after another one could answer "the server is busy" for half a minute; it now starts within a few seconds.
- 360p and HEVC videos declared the wrong compatibility level, which strict players could refuse.
- Two finished video caches that a restart had left marked "in use" could never be cleaned up; they now are.
