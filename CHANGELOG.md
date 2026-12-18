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
- Channel trailer: pick one of your videos to play muted at the top of your channel (Settings > Channel page). It stays still with reduced motion, previews off or data saver.
- Shelves on your channel: up to 6 rows of your choice (latest uploads, videos, pictures, a collection, a series or things you liked), each for everyone, followers, friends or only you.
- "Start here" on your channel: pin a post and a series for new visitors.
- Search a channel: the search box on a channel finds that creator's posts as you type.
- Channel stats and an upload calendar you can show on your channel (views, likes, hours watched, top tags; updated nightly).
- Verified links: your website gets a ✓ on your channel once it links back to you (rel="me" or a /.well-known/nyxframe.txt file).
- Channel status with an end date ("On a break until June"); while it's set you're left out of "people to follow" suggestions.
- Short channel links: /@yourname opens your channel, and link previews of a channel now show a card with your colour, picture and a QR code.
- Look templates: save your channel's look, share it in the template gallery, or wear someone else's in one tap (Settings > Channel page).
- Household profiles can be Kids, Teen or 18+, with an emoji of their own. Kids profiles can't comment or send messages; Kids and Teen never see 18+ posts.
- [iOS] Add, rate (Kids / Teen / 18+), give an emoji to or remove household profiles in the app: touch and hold a profile on Who's watching.
- [tvOS] Each Apple TV user can keep their own Nyxframe profile, where tvOS shares who is using the TV.
- Settings > Devices & sync: see every device signed in to your account, sign one out, sign out all the others, or sign out everywhere.
- You get a notification when your account signs in on a new kind of device.
- Continue on another device: send the video you're watching, at the same second, to your phone, Apple TV or another browser ("Continue on another device…" in Share on the website, in the ⋯ menu on iPhone). It opens there right away, or the next time Nyxframe is open.
- Changes show up on your other devices the moment they happen: progress, your queue, notes, hidden posts, settings, notifications and messages (no more waiting for the next refresh).
- Sign in to the website with your phone: "Sign in with your phone" on the sign-in page shows a QR code to approve in the app or on a phone that's signed in.
- Switch between several accounts on the website (user menu > Switch account) and on iPhone (Settings > Devices & accounts), without signing in each time.
- Settings > Devices & sync lists the offline videos each of your devices keeps, and you can delete them from another device.
- Import your YouTube subscriptions: choose subscriptions.csv from Google Takeout on the Playlists page and pick which channels to follow (new videos only).
- Choose to keep this device's own player settings instead of the synced ones (Settings > Devices & sync).
- [iOS] Upload: trim videos and turn videos or pictures before posting, keep camera info if you want it, see how much storage the upload takes, and get asked first if you already posted that exact file.
- [iOS] Upload: Recent uploads (the clock button) lists your uploads of the last day, with Retry for ones that failed on the server.
- Drag a whole folder onto the upload page: every picture and video in it is queued (up to 500), with each folder as the subcategory.
- Videos without a downloadable original can now be cast and sent to AirPlay too, in browsers that play HLS themselves (Safari, Chrome on Android).
- Videos start faster: resting the pointer on a video card (or pressing it on a phone) loads the start of that video ahead, and the next video loads in the last seconds of the one you're watching.
- Sleep timer for videos: the moon button in the player stops playback at the end of the video or after 15, 30 or 60 minutes, fading the sound out.
- Zoom into a video: pinch on phones or Ctrl + scroll on a computer, then drag to look around.
- Cast and AirPlay button in the player, where the browser supports it.
- On phones, press and hold a playing video to watch at 2× until you let go.
- Play all and Shuffle on pages with videos: play a category, collection or search from start to end, or in random order.
- Previous and Next under a post take you through the page you opened it from (also Shift + P / Shift + N, and swipes on pictures).
- Home marks posts that are new since your last visit and shows where you're caught up.
- "Watching now": a video shows how many people are watching it at the same moment.
- Uploads pick up where they left off: if the page is reloaded or the connection drops, choosing the same file again resumes from what already arrived (for 12 hours).
- Upload from your phone: "Send from your phone" on the upload page shows a QR code. Scan it and your phone can send photos and videos to your account for 30 minutes without signing in; they arrive private for you to finish.
- Drop files on any page, or paste a picture, and the upload page opens with them already chosen.
- Choose a whole folder to upload: every picture and video in it is queued, and each file's folder becomes its subcategory.
- Saved upload details: save a category, tags, visibility and options as a named set and use it again on any device. "Use these details for all files" copies them across a whole batch.
- Trim and turn before posting: set a start and end for a video (or take them from the preview) and turn videos or pictures a quarter turn. Cuts land exactly where you set them.
- A slider under the video preview to pick the exact frame for the thumbnail.
- The upload page shows how much room your files will take before you send them, and a Recent uploads list with Retry for ones that failed on the server (no need to send the file again).
- Before uploading, Nyxframe checks whether you already posted that exact file and asks first.
- A notification when an upload that took a while to process is ready.
- Playlists and channels: Preview before following shows how many videos would come in, how long they run, what the filters leave out and why, and the first few.
- Playlists: new filters for a minimum number of views and a "published on or after" date, plus "Skip re-uploads" (same title and length as one of your posts).
- Playlists: choose the download quality (up to 1080p, 720p or 480p) and whether big videos may be shrunk later.
- Playlists: choose what happens when a video leaves the playlist or YouTube: keep the post, keep it and tell you, or make it private.
- Playlists: a weekly summary notification instead of one per batch, if you prefer.
- Playlists: follow Vimeo, Twitch and Dailymotion channels and playlists too.
- Playlists: videos keep their YouTube chapters, and skip segments are ready from the first view.
- Playlists: each one shows how healthy it is: the last error, a warning after several failed checks in a row, what most failed videos had in common, and how many left the source. You get a notification if checks keep failing.
- [iOS] "Verify with Apple" on iOS 26 or later: confirm you're 18 or older with the age on your Apple Account instead of typing a birthdate. Nyxframe only learns whether you're 18+.
- Videos saved from YouTube now use YouTube's own captions when it has them (written captions show without "(auto)"), and English captions for videos in other languages come along too. Captions are made once per video and kept for everyone.
- Replace a picture post's image: in Edit post (Studio on the website, the edit sheet on iPhone) choose "Replace image" to swap in a better copy, like an upscaled version. Title, tags, likes, comments and links stay, and the new picture shows everywhere right away.
- Nyxframe Radio: the background music is now one soundtrack for the whole site. Every visitor, on the website, iPhone and Apple TV, hears the same song at the same moment, with Up next, Recently played and how many are listening. Your volume, mute, crossfade and sleep timer are still your own.
- Admin: a YouTube tab to replace the site's YouTube cookies when YouTube invalidates them (paste or upload a cookies.txt or a cookie-extension JSON export, tested before saving), with a status check every 6 hours.
- Admin: Music has "On the air" controls: skip for everyone, put a track on now or next, and pick the station for the whole site.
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
- Deleted posts stay in Studio's Trash for 30 days (was 10) so you can restore them.
- When two devices disagree about where you are in a video, the newest change wins, and a video you finished stays finished even if an offline device reports an older spot later.
- The server keeps fewer database connections open when it is quiet, so it uses less memory on the host.
- Server moved to Alpine 3.25 (from 3.21): newer system libraries, ffmpeg and Node for YouTube imports.
- YouTube imports fix themselves when yt-dlp needs a newer JavaScript runtime: the server fetches one and pauses downloads instead of failing them, and the server's system is kept on the newest Alpine release.
- Sharper 720p and 1080p: higher bitrates for the GPU-encoded qualities (720p 4.5 Mbit/s, 1080p 8, 1440p 14; 1.5x for 60 fps), and imported videos are no longer squeezed below their source. Existing videos get the new quality the next time they are watched.
- Every finished upload now sends a "is ready" notification, not only slow ones.
- AltStore / SideStore: use https://gallery.xenusanimations.studio/altstore.json. It lists every Xenus app and keeps updating while the GitHub repositories are private (the old GitHub source links stop updating then).
- Videos load lighter and start sooner in the browser: new video qualities are stored as fragmented MP4 (CMAF), which plays without being repackaged on your device. Existing videos keep working as they are.
- Apple TV scrub previews also work for videos stored the new way.
- The player no longer downloads a higher quality than its size on screen can show (a small window or the mini player); it goes back up in full screen.
- Cards show the picture's main colour while their thumbnail loads, and phones and small cards get smaller thumbnails.
- Pages begin loading their styles, player code and main picture sooner (Early Hints).
- Coming back to a video after more than an hour starts it a few seconds before where you stopped.
- New videos from followed YouTube channels arrive within minutes: Nyxframe now hears from YouTube when a channel posts, and checks feeds between full listings.
- Playlist downloads speed up when the server is idle and slow down when it's busy or YouTube pushes back.
- Pictures lose their location, camera details and time taken before they leave your device, unless you turn on "Keep camera info". Pictures already on Nyxframe are cleaned too.
- Uploads send bigger pieces, more at a time, on fast connections, and every piece is checked so a damaged one is sent again instead of breaking the file.
- If an age check from your Apple Account shows you're under 18, 18+ posts stay hidden and typing an older birthdate no longer unlocks them.
- The site stays quicker while YouTube videos are being imported: imports and other background work now use only the server's spare time, wait while it is busy, and download more steadily.
- [tvOS] When a video keeps stopping to load, the Apple TV steps down to a smaller quality by itself for that video (your chosen quality stays for the next one). A video stuck loading is reloaded at the same spot, and one stopped by a dropped network starts again by itself once you're back online.
- [tvOS] Fewer errors on a weak connection: a dead network is noticed in seconds instead of half a minute, a busy server is retried after the wait it asks for, a reply cut off halfway is fetched again, and a like, comment or party action is never sent twice after a timeout.
- [iOS] A video stuck loading is reloaded at the same spot, and one stopped by a dropped network starts again by itself once you're back online.
- [iOS] Fewer errors on a weak connection: a dead network is noticed in seconds instead of half a minute, a busy server is retried after the wait it asks for, a reply cut off halfway is fetched again, and a like, comment or party action is never sent twice after a timeout.
- Busy evenings play smoother: when many people watch at once and the site's connection fills up, new viewers start at a slightly lower top quality instead of everyone's video stopping to buffer. People already watching are not affected.
- Imported YouTube videos take about a third less space: each one is re-encoded once in the background and only swapped in when it looks the same as the download, so the site can hold more videos.
- New videos nobody has opened yet are prepared in one light quality instead of all five; the others are made the moment someone asks for them, which roughly halves the space each new video takes.
- YouTube imports now use the nightly build of yt-dlp, updated automatically within about 20 minutes of each new nightly, so fixes for YouTube changes arrive sooner.
- [iOS] [tvOS] The music player shows the site radio: no per-person stations, radio mode or "never play this", and Skip is for the site owner only.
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
- Videos get their other qualities ready faster and with less work on the server: when a video's sound already fits a quality, it is kept as is instead of being converted again for each one. Playlist imports also read each new video from the drive once less.

### Fixed
- YouTube playlist and channel imports download again: every video was failing with "Requested format is not available" after YouTube's latest change.
- Playlist notifications go out as soon as each video is posted (and the same notice updates as more arrive), so a server restart in the middle of a download pass no longer loses them.
- A video quality that was just starting could be wrongly skipped as unplayable if its first piece was fetched mid-write; the server now waits until it is complete.
- A video trimmed to start past its end, or a cut that fails, keeps the original instead of posting an empty video; a stuck cut gives up after 30 minutes.
- A failed upload is only kept for Retry when the server has room for it.
- Pausing during the sleep timer's fade puts the volume back; zoom resets when the video changes.
- The phone "drop anywhere" and folder pickers stop at a sensible number of files instead of freezing the page.
- Casting switches the player to the original file properly instead of leaving the stream running underneath.
- Playlist videos that are premieres or live streams now wait until they air instead of failing; ones that already failed this way are queued again.
- Videos saved from YouTube get YouTube's captions even when YouTube asks the site to sign in first, instead of waiting for captions to be made from scratch.
- Verifying your age for 18+ posts no longer fails with "Invalid birthdate".
- The site stays up if the server's graphics chip freezes: video encoding now runs separately, stuck encodes are stopped, and encoding pauses and resumes by itself after a graphics driver fault while finished videos keep playing.
- [iOS] [tvOS] 1080p videos no longer play in the HEVC version that could show garbled or stray lines at the bottom; they play in H.264 instead.
- [tvOS] Browse (Atlas) no longer piles its letters and filters on top of each other: A to Z jumps are one "Jump to a letter" button, and each filter shows its name over its value without squeezing.
- The AltStore/SideStore source and the Apps page showed an old logo for Lumisound; they now show its real app icon, and changed icons appear right away.
- Some qualities of a video stopped before the end, started part-way in, or skipped a moment: a quality now only counts as ready when the whole video is there, and the broken ones are repaired or made again.
- Opening a video right after another one could answer "the server is busy" for half a minute; it now starts within a few seconds.
- 360p and HEVC videos declared the wrong compatibility level, which strict players could refuse.
- Two finished video caches that a restart had left marked "in use" could never be cleaned up; they now are.

### Security
- Signing out now ends that device's session on the server too, and changing your password or two-factor settings signs every other device out.
- A two-factor code works only once.
- Failed sign-ins lock out only the address they came from, so someone else can't lock you out of your account; repeated failures for one name are slowed down instead.
- A device switched to a kids profile stays on it, whatever an old app or a cleared cookie asks for, until someone switches away with the PIN.
- Suspended accounts are treated as signed out everywhere, including pages that were still readable.
- The private downloader connects only to the exact address it checked, so a link can't be redirected into the home network between the check and the download.
- Exact (re-encoded) video trims run one at a time on the server; one that waits too long uses the nearest keyframe instead.
- [iOS] The "already posted" check only hashes files up to 512 MB and gives up after 15 seconds per file, so it never holds up an upload.
- A phone upload link can only send files (up to 100 per link): it can no longer list, retry or change your other uploads, and what it sends always arrives private.
- "Watching now" only counts viewers of posts they are allowed to see, and its records are cleared every five minutes.
- Playlist previews and pasted links are limited (two previews at a time for the whole site, a few kept per person), and a followed site link must stay on that site.
- Turning a picture refuses images with absurd dimensions instead of using up the server's memory, and a picture whose metadata can't be read is kept as it was instead of failing.
- Every new feature can be switched off on the server without a rebuild, and features wait until the database upgrade has run instead of failing.
- Another website can no longer post to Nyxframe as you while you're signed in (likes, comments, messages, settings): changes now have to come from Nyxframe itself or the apps.
- Setting up two-factor sign-in again no longer switches off the one you have; turn it off first (that asks for your password). Password and 2FA checks are now limited to a few tries at a time.
- Notifications can only be delivered to real browser push services.
- [iOS] [tvOS] The app only sends your sign-in to the Nyxframe server over an encrypted connection (or to a server on the device itself), never to a plain-http address.
- The server stays responsive when lots of large uploads arrive at once, and no single database query can run for more than two minutes.
