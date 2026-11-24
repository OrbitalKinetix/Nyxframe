# Nyxframe Apple TV — Top Shelf extension

What tvOS shows on the Home screen when Nyxframe is in the top row. Reads `TopShelf/topshelf.json` from the App
Group (written by the app's Rust core, `rust/core/src/tv.rs` `refreshTopShelf`); no networking, no Rust linked in.

- [x] Sections: Continue Watching (progress bars), Trending on Nyxframe, New Videos; each item opens the post
      (`nyxframe://media/ID`) or plays it (`?t=<resume>`)
- [x] Embedded in the app (PlugIns/NyxframeTVTopShelf.appex), ad-hoc signed with the App Group; the release checks it
- [ ] On a device: images load (they are server URLs), Play resumes, the shelf updates after watching something
- [ ] Ideas: a "Night Gallery" carousel style (`TVTopShelfCarouselContent`) for signed-out installs
