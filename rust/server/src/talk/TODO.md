# server/src/talk — to do

Social part 2 (2026-12-18, plan section 2). Overview in `mod.rs`.

## Done
- prefs.rs: `users.social` (comment controls, DM muted words, read receipts, presence, notification kinds off,
  quiet hours with the browser's UTC offset, push digest at 18:00 local). 60 s cache, 5,000 people max.
- comments.rs: creator heart, pinned comment (`media_items.pinned_comment_id`), held comments (held words,
  restricted people) + approve, followers-only and slow mode (rejects), mention cap 20/hour + `guard::post_for`.
- reposts.rs, circle.rs (close friends ≤150, presence private by default, friends watching now, party invites),
  collab.rs (shared collections ≤20 members; members edit items), dm.rs (reactions, reply-to, read receipts
  opt-in, muted words / restrict -> quiet delivery), posts.rs (community posts + polls 2-4 choices ≤7 days),
  reports.rs (moment + outcome notification).
- Suggestions: CLIP look-alike creators (localai::neighbours over the last 6 likes) + mutual count.
- Restrict is a `user_blocks.kind`; feed filters skip it (`kind <> 'restrict'`), notifications from them stay quiet.
- Timestamped comments already existed (rich_text + crowd moments on the seek bar); held comments are left out.

## Open
- [ ] Apps: comment hearts/pins/held flags in the iPhone comments list (its comments still go through Swift
      networking; move them to the core first), message reactions/replies in the apps, community tab in the apps.
- [ ] Party invite button in the web party panel (API `/api/me/party-invite` is ready).
- [ ] Kill switches: GALLERY_DISABLE_{SOCIAL_PREFS,COMMENT_CONTROLS,COMMENT_HEARTS,COMMENT_PINS,REPOSTS,CLOSE_FRIENDS,
      PRESENCE,PARTY_INVITES,SHARED_COLLECTIONS,DM_FILTERS,DM_REACTIONS,COMMUNITY_POSTS,PUSH_DIGEST}.
