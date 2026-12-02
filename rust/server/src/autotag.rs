//! Automatic tags for every upload (site, iPhone and playlist imports).
//!
//! How real auto-taggers do it, and what this takes from each:
//! - entity linking: a dictionary of canonical entities and their aliases
//!   (`autotag_kb.json`); a name that means several things ("Foxy", "Mira",
//!   "Shadow", "Cell") only counts when its franchise shows up too;
//! - booru tag implications: a character implies its group and franchise,
//!   transitively (rumi -> huntrix -> kpop-demon-hunters);
//! - YouTube tag extractors: the uploader's own tags are read, but only kept
//!   when they name a known entity (raw YouTube tags are mostly SEO filler);
//! - the site's own vocabulary: every category / subcategory name the owner
//!   made is a tag the generator can give out, so new franchises need no code.
//!
//! The output goes in the post's `tags` field only, spelled the way the
//! library already spells tags (lowercase, dashes): `kpop-demon-hunters`,
//! `son-goku`, `five-nights-at-freddys`. The uploader's own tags always come
//! first and are never dropped.

use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

#[derive(Deserialize)]
struct Entity {
    t: String,
    k: String,
    a: Vec<String>,
    #[serde(default)]
    i: Vec<String>,
    #[serde(default)]
    c: Vec<String>,
}

#[derive(Deserialize)]
struct Format {
    t: String,
    a: Vec<String>,
}

#[derive(Deserialize)]
struct RawKb {
    entities: Vec<Entity>,
    formats: Vec<Format>,
    generic_categories: Vec<String>,
}

struct Kb {
    entities: Vec<Entity>,
    /// Normalised alias -> entity indexes.
    alias: HashMap<String, Vec<usize>>,
    by_tag: HashMap<String, usize>,
    formats: HashMap<String, String>,
    generic: HashSet<String>,
    longest: usize,
}

static KB: LazyLock<Kb> = LazyLock::new(|| {
    let raw: RawKb = serde_json::from_str(include_str!("autotag_kb.json")).expect("autotag_kb.json");
    let mut alias: HashMap<String, Vec<usize>> = HashMap::new();
    let mut longest = 1;
    for (i, e) in raw.entities.iter().enumerate() {
        // The tag itself is an alias too, if it's more than one word (a
        // one-word tag like "portal" only matches through its alias list).
        let own = e.t.replace('-', " ");
        for a in e.a.iter().chain(own.contains(' ').then_some(&own)) {
            let n = normalize(a);
            if n.is_empty() {
                continue;
            }
            longest = longest.max(n.split(' ').count());
            let v = alias.entry(n).or_default();
            if !v.contains(&i) {
                v.push(i);
            }
        }
    }
    let by_tag = raw.entities.iter().enumerate().map(|(i, e)| (e.t.clone(), i)).collect();
    let mut formats = HashMap::new();
    for f in &raw.formats {
        for a in &f.a {
            formats.insert(normalize(a), f.t.clone());
            longest = longest.max(a.split(' ').count());
        }
    }
    let generic = raw.generic_categories.iter().map(|g| normalize(g)).collect();
    Kb { entities: raw.entities, alias, by_tag, formats, generic, longest }
});

/// Lowercase ASCII words: apostrophes dropped ("freddy's" -> "freddys"),
/// accents folded, everything else a word break.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = true;
    for c in s.chars() {
        let c = match c {
            '\'' | '\u{2019}' | '\u{2018}' | '`' => continue,
            'é' | 'è' | 'ê' | 'ë' | 'É' => 'e',
            'á' | 'à' | 'â' | 'ä' | 'ã' => 'a',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            '&' => {
                if !space {
                    out.push(' ');
                }
                out.push_str("and ");
                space = true;
                continue;
            }
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            space = false;
        } else if !space {
            out.push(' ');
            space = true;
        }
    }
    out.trim_end().to_string()
}

/// The library's tag spelling: words joined by dashes.
pub fn tag_of(name: &str) -> String {
    normalize(name).replace(' ', "-")
}

/// What an upload says about itself.
#[derive(Default)]
pub struct Input<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub filename: &'a str,
    /// The uploader's own tags (typed in, or the playlist's).
    pub user_tags: &'a [String],
    /// Main category first, then the extra ones; then subcategories.
    pub categories: &'a [String],
    pub subcategories: &'a [String],
    /// The source's own tags (YouTube keywords), its channel and playlist.
    pub source_tags: &'a [String],
    pub channel: &'a str,
    pub playlist: &'a str,
}

/// A category / subcategory name the site has (the learned vocabulary).
#[derive(Clone, Debug)]
pub struct Learned {
    pub tag: String,
    pub words: String,
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Field {
    /// Category, subcategory, playlist, channel, the user's and the source's tags.
    Placement,
    Title,
    Description,
}

struct Hit {
    tag: String,
    rank: u8,
    order: usize,
    needs: Vec<String>,
    implies: Vec<String>,
}

fn rank_of(kind: &str) -> u8 {
    match kind {
        "creator" => 0,
        "series" => 1,
        "franchise" => 2,
        "learned" => 3,
        "game" => 4,
        "group" => 5,
        "character" => 6,
        "song" | "form" => 7,
        "genre" => 8,
        "platform" | "company" => 9,
        _ => 10,
    }
}

/// Every (start, len) phrase of the text, longest first at each start,
/// skipping words a longer match already used.
fn phrases(words: &[&str], longest: usize, mut f: impl FnMut(&str) -> bool) {
    let mut at = 0;
    while at < words.len() {
        let mut used = 1;
        for len in (1..=longest.min(words.len() - at)).rev() {
            if f(&words[at..at + len].join(" ")) {
                used = len;
                break;
            }
        }
        at += used;
    }
}

/// The automatic tags for an upload (without the user's own), best first, at
/// most `max`. `learned` is the site's category vocabulary.
pub fn generate(input: &Input, learned: &[Learned], max: usize) -> Vec<String> {
    let kb = &*KB;
    let mut hits: Vec<Hit> = vec![];
    let mut order = 0usize;
    let learned_map: HashMap<&str, &Learned> = learned.iter().map(|l| (l.words.as_str(), l)).collect();
    let learned_longest = learned.iter().map(|l| l.words.split(' ').count()).max().unwrap_or(1);
    let longest = kb.longest.max(learned_longest).min(8);
    let mut add_text = |text: &str, field: Field, hits: &mut Vec<Hit>| {
        let norm = normalize(text);
        let words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
        phrases(&words, longest, |p| {
            let mut found = false;
            // "Freddy's" -> "freddys" -> "freddy".
            let ids = kb.alias.get(p).or_else(|| p.strip_suffix('s').filter(|q| q.rsplit(' ').next().is_some_and(|w| w.len() >= 4)).and_then(|q| kb.alias.get(q)));
            if let Some(ids) = ids {
                for &i in ids {
                    let e = &kb.entities[i];
                    let needs = if ambiguous(p, e) { e.c.clone() } else { vec![] };
                    // The description is free text: only names that can't
                    // mean something else count there.
                    if field == Field::Description && (!needs.is_empty() || p.len() < 5) {
                        continue;
                    }
                    order += 1;
                    hits.push(Hit { tag: e.t.clone(), rank: rank_of(&e.k), order, needs, implies: e.i.clone() });
                    found = true;
                }
            }
            if !found {
                if let Some(l) = learned_map.get(p) {
                    // A one-word category name ("Portal", "Etika") only from
                    // the placement fields; longer names from the title too.
                    let ok = match field {
                        Field::Placement => true,
                        Field::Title => p.contains(' '),
                        Field::Description => false,
                    };
                    if ok {
                        order += 1;
                        hits.push(Hit { tag: l.tag.clone(), rank: rank_of("learned"), order, needs: vec![], implies: vec![] });
                        found = true;
                    }
                }
            }
            found
        });
    };
    // Placement first (what the uploader chose), then the title, then the rest.
    for c in input.categories.iter().chain(input.subcategories) {
        for part in split_parens(c) {
            add_text(&part, Field::Placement, &mut hits);
        }
    }
    add_text(input.playlist, Field::Placement, &mut hits);
    add_text(input.channel, Field::Placement, &mut hits);
    for t in input.user_tags {
        add_text(&t.replace(['-', '_'], " "), Field::Placement, &mut hits);
    }
    add_text(input.title, Field::Title, &mut hits);
    let stem = input.filename.rsplit_once('.').map(|s| s.0).unwrap_or(input.filename);
    if !crate::ai::is_low_signal_filename(input.filename) {
        add_text(&stem.replace(['_', '-'], " "), Field::Title, &mut hits);
    }
    // Source keywords: one at a time, whole keyword or a phrase inside it.
    for t in input.source_tags.iter().take(60) {
        add_text(t, Field::Placement, &mut hits);
    }
    add_text(&crate::util::cut(input.description, 600), Field::Description, &mut hits);

    // Resolve: names without a context rule count at once; the others once
    // their franchise (or anything that implies it) is in. Implications are
    // followed transitively.
    let mut have: HashSet<String> = HashSet::new();
    let close = |tag: &str, have: &mut HashSet<String>| {
        let mut stack = vec![tag.to_string()];
        while let Some(t) = stack.pop() {
            if have.insert(t.clone()) {
                if let Some(&i) = kb.by_tag.get(&t) {
                    stack.extend(kb.entities[i].i.iter().cloned());
                }
            }
        }
    };
    for t in input.user_tags {
        close(&tag_of(t), &mut have);
    }
    let mut accepted: Vec<usize> = vec![];
    loop {
        let before = accepted.len();
        for (n, h) in hits.iter().enumerate() {
            if accepted.contains(&n) {
                continue;
            }
            if h.needs.is_empty() || h.needs.iter().any(|c| have.contains(c)) {
                accepted.push(n);
                close(&h.tag, &mut have);
                for i in &h.implies {
                    close(i, &mut have);
                }
            }
        }
        if accepted.len() == before {
            break;
        }
    }
    let mut out: Vec<(u8, usize, String)> = vec![];
    let push = |out: &mut Vec<(u8, usize, String)>, rank: u8, order: usize, tag: String| {
        if let Some(o) = out.iter_mut().find(|o| o.2 == tag) {
            if (rank, order) < (o.0, o.1) {
                o.0 = rank;
                o.1 = order;
            }
        } else {
            out.push((rank, order, tag));
        }
    };
    for &n in &accepted {
        let h = &hits[n];
        push(&mut out, h.rank, h.order, h.tag.clone());
    }
    // Implied tags (franchise of a character, group of a member) rank by
    // their own kind, after anything named outright.
    for t in &have {
        if let Some(&i) = kb.by_tag.get(t) {
            push(&mut out, rank_of(&kb.entities[i].k), usize::MAX / 2, t.clone());
        }
    }
    let user: HashSet<String> = input.user_tags.iter().map(|t| t.to_lowercase()).collect();
    out.retain(|o| !user.contains(&o.2));
    out.sort();
    let mut tags: Vec<String> = vec![];
    let mut characters = 0;
    for (rank, _, t) in out {
        if rank == rank_of("character") {
            characters += 1;
            if characters > 5 {
                continue;
            }
        }
        tags.push(t);
    }
    // A let's play names its game: a known game / franchise anywhere, or one
    // of the site's own names in the title itself.
    // A let's play names a known game: the site's own names are as often a
    // show or a reading series ("Your Human and You - Chapter 3 - Part 1").
    let named_game = accepted.iter().map(|&n| &hits[n]).any(|h| kb.by_tag.get(&h.tag).is_some_and(|&i| matches!(kb.entities[i].k.as_str(), "game" | "franchise" | "series")));
    // "Episode 3" is as often a show as a let's play: only with a known game.
    let known_game = accepted.iter().any(|&n| kb.by_tag.get(&hits[n].tag).is_some_and(|&i| kb.entities[i].k == "game"));
    tags.extend(formats(input, named_game, known_game, &user).into_iter().take(2));
    let mut seen = HashSet::new();
    tags.retain(|t| seen.insert(t.clone()));
    tags.truncate(max);
    tags
}

/// Whether this alias of an entity with a context rule needs that context:
/// one-word names ("Foxy", "Kurumi"), "the ..." names and song titles do;
/// a full name ("Kurumi Tokisaki", "Shadow the Hedgehog") doesn't.
fn ambiguous(alias: &str, e: &Entity) -> bool {
    !e.c.is_empty() && (!alias.contains(' ') || alias.starts_with("the ") || e.k == "song")
}

/// "KPOP Demon Hunters (Huntrix)" -> the whole name, its main part and the part in brackets.
fn split_parens(name: &str) -> Vec<String> {
    let mut v = vec![name.to_string()];
    if let (Some(a), Some(b)) = (name.find('('), name.rfind(')')) {
        if a < b {
            v.push(name[..a].trim().to_string());
            v.push(name[a + 1..b].trim().to_string());
        }
    }
    v
}

/// What kind of video it is, from the title (and the playlist's name).
fn formats(input: &Input, named_game: bool, known_game: bool, user: &HashSet<String>) -> Vec<String> {
    let kb = &*KB;
    let mut out: Vec<String> = vec![];
    let raw = format!("{} {}", input.title, input.playlist).to_lowercase();
    let norm = normalize(&raw);
    let words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    phrases(&words, kb.longest.min(4), |p| match kb.formats.get(p) {
        Some(t) => {
            out.push(t.clone());
            true
        }
        None => false,
    });
    // "Part 3", "#5", "Episode 2", "Pt. 4" on a named game = a let's play.
    let numbered = raw.split('#').skip(1).any(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        || words.windows(2).any(|w| matches!(w[0], "part" | "pt" | "ep" | "day" | "night") && w[1].chars().all(|c| c.is_ascii_digit()));
    let episode = words.windows(2).any(|w| w[0] == "episode" && w[1].chars().all(|c| c.is_ascii_digit()));
    let tutorial = ["tutorial", "how to", "guide", "setup", "update"].iter().any(|w| norm.contains(w));
    // Numbered fan animations, dubs and readings aren't anyone playing a game.
    let not_play = ["animation", "animated", "reanimated", "fandub", "fandubs", "dub", "dubbed", "parody", "parodies", "ai generated", "ai series", "sfm", "fanfic", "reading", "music video", "comedy", "skit"];
    let not_play = not_play.iter().any(|w| has_phrase(&norm, w)) || user.iter().any(|u| not_play.iter().any(|w| has_phrase(&normalize(&u.replace('-', " ")), w)));
    if ((numbered && named_game) || (episode && known_game)) && !tutorial && !not_play {
        out.insert(0, "lets-play".into());
    }
    if input.source_tags.iter().any(|t| t.eq_ignore_ascii_case("shorts") || t.eq_ignore_ascii_case("#shorts")) {
        out.push("shorts".into());
    }
    let mut seen = HashSet::new();
    out.retain(|t| !user.contains(t) && seen.insert(t.clone()));
    out
}

/// The uploader's tags first (never dropped), then the automatic ones, then
/// any other suggestions, deduplicated without regard to case, at most `max`.
pub fn merge(user: &[String], auto: &[String], extra: &[String], max: usize, max_len: i64) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for t in user.iter().chain(auto).chain(extra) {
        let t = crate::media::normalize_upload_tag(t, max_len);
        if t.is_empty() || out.iter().any(|o| o.eq_ignore_ascii_case(&t)) {
            continue;
        }
        if out.len() >= max {
            break;
        }
        out.push(t);
    }
    out
}

// ---- playlist placement -------------------------------------------------------------------------------
//
// A playlist import lists subcategories and tags for its videos. Before
// 2026-12-02 every video got all of them (a Mankaroy "New Super Luigi U"
// video sat in Mario Kart, Wii Sports and Luigi's Mansion). They are a menu:
// - specific entries (a game, character, platform, topic or format that some
//   of the playlist's videos name and others don't) go only on the videos
//   that name them;
// - whole-playlist entries (themes and people: "Noble", "Catgirls", "Horror",
//   anything naming the playlist / channel / category itself, or that no
//   title or every title names) stay on every video;
// - catch-all buckets ("Entertainment", "Other") only get the videos no
//   specific entry matched.

/// Lowercase words with a plural / possessive "s" taken off ("Wii's" = "wii",
/// "Challenges" = "challenge", "Bros" = "bro"), so either form matches.
pub fn singular_words(s: &str) -> String {
    normalize(&s.replace(['-', '_'], " ")).split(' ').filter(|w| !w.is_empty()).map(|w| if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") { &w[..w.len() - 1] } else { w }).collect::<Vec<_>>().join(" ")
}

fn has_phrase(hay: &str, needle: &str) -> bool {
    !needle.is_empty() && format!(" {hay} ").contains(&format!(" {needle} "))
}

/// The KB entity a placement name stands for: its own tag, or an alias of
/// something narrower than a whole franchise ("Mario Kart" = mario-kart,
/// "Jailbreaks" = jailbreak; "Sonic 06" = sonic-06, not all of Sonic).
fn entity_for(words: &str) -> Option<&'static Entity> {
    let kb = &*KB;
    if words.is_empty() {
        return None;
    }
    if let Some(e) = kb.entities.iter().find(|e| singular_words(&e.t.replace('-', " ")) == words) {
        return Some(e);
    }
    kb.entities.iter().find(|e| !matches!(e.k.as_str(), "franchise" | "company") && e.a.iter().any(|a| singular_words(a) == words) && !(!e.c.is_empty() && !words.contains(' ')))
}

fn format_for(words: &str) -> Option<String> {
    let kb = &*KB;
    kb.formats.iter().find(|(a, t)| singular_words(a) == words || singular_words(&t.replace('-', " ")) == words).map(|(_, t)| t.clone())
}

/// What one video says about itself, for placement matching.
pub struct VideoText<'a> {
    pub title: &'a str,
    pub source_tags: &'a [String],
}

/// Whether `name` (a subcategory / tag) is about this video: named in its
/// title or keywords, or the KB entity / format it stands for is found there.
pub fn names_video(name: &str, v: &VideoText) -> bool {
    let words = singular_words(&split_parens(name).into_iter().last().unwrap_or_default());
    let words = if words.is_empty() { singular_words(name) } else { words };
    let full = singular_words(name);
    let texts: Vec<String> = std::iter::once(v.title.to_string()).chain(v.source_tags.iter().take(60).cloned()).map(|t| singular_words(&t)).collect();
    if texts.iter().any(|t| has_phrase(t, &full) || has_phrase(t, &words)) {
        return true;
    }
    let input = Input { title: v.title, source_tags: v.source_tags, ..Default::default() };
    if let Some(e) = entity_for(&full).or_else(|| entity_for(&words)) {
        return generate(&input, &[], 64).contains(&e.t);
    }
    if let Some(f) = format_for(&full).or_else(|| format_for(&words)) {
        let none = HashSet::new();
        return formats(&input, true, true, &none).contains(&f);
    }
    false
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Role {
    Bucket,
    Whole,
    /// Decided by how many of the playlist's titles name it.
    ByTitles,
}

fn role(name: &str, context: &[String]) -> Role {
    let kb = &*KB;
    let full = singular_words(name);
    if kb.generic.iter().any(|g| singular_words(g) == full) {
        return Role::Bucket;
    }
    // Names the playlist, channel or category itself.
    let parts: Vec<String> = split_parens(name).iter().map(|p| singular_words(p)).filter(|p| !p.is_empty()).collect();
    if context.iter().map(|c| singular_words(c)).any(|c| parts.iter().any(|p| has_phrase(&c, p))) {
        return Role::Whole;
    }
    if let Some(e) = entity_for(&full) {
        return if matches!(e.k.as_str(), "genre" | "company" | "creator") { Role::Whole } else { Role::ByTitles };
    }
    if format_for(&full).is_some() || full.contains(' ') {
        return Role::ByTitles;
    }
    // One word nothing knows: a co-host or a cast member ("Noble", "Joker",
    // "Palutena"), there for the whole playlist even if a title names them.
    Role::Whole
}

/// A KB character / group: in a whole story even when few titles name it.
fn cast_member(name: &str) -> bool {
    entity_for(&singular_words(name)).is_some_and(|e| matches!(e.k.as_str(), "character" | "group"))
}

/// A ByTitles name that no title names: a story-wide cast member or a theme
/// stays on every video; a game, event, platform, topic or format that never
/// shows up fits none of them.
fn unnamed_is_whole(name: &str) -> bool {
    let full = singular_words(name);
    if format_for(&full).is_some() {
        return false;
    }
    match entity_for(&full) {
        Some(e) => matches!(e.k.as_str(), "character" | "group" | "series" | "song"),
        None => true,
    }
}

/// The specific things a multi-word name is about ("PS5 Piracy" -> ps5,
/// "Console Jailbreaks" -> jailbreak): games, platforms, events and topics
/// it names, minus ones another of them implies.
fn anchors(name: &str) -> Vec<String> {
    let kb = &*KB;
    let found: Vec<&Entity> = generate(&Input { title: name, ..Default::default() }, &[], 64)
        .iter()
        .filter_map(|t| kb.by_tag.get(t).map(|&i| &kb.entities[i]))
        .filter(|e| matches!(e.k.as_str(), "game" | "platform" | "event" | "topic"))
        .collect();
    found.iter().filter(|e| !found.iter().any(|o| o.i.contains(&e.t))).map(|e| e.t.clone()).collect()
}

/// Whether a video is about an extra category: named outright, or (for a
/// name like "PS5 Piracy") the video is about all of its anchors.
fn category_names_video(name: &str, v: &VideoText) -> bool {
    if names_video(name, v) {
        return true;
    }
    let a = anchors(name);
    if a.is_empty() {
        return false;
    }
    let got = generate(&Input { title: v.title, source_tags: v.source_tags, ..Default::default() }, &[], 64);
    a.iter().all(|t| got.contains(t))
}

/// Extra categories are broad shelves: only a game, platform, event or topic
/// (or a name built on one, "PS5 Piracy") is per video; creators, franchises,
/// genres, formats, themes and the playlist's own names stay on all.
fn category_is_specific(name: &str, context: &[String]) -> bool {
    let full = singular_words(name);
    let kb = &*KB;
    if kb.generic.iter().any(|g| singular_words(g) == full) {
        return false;
    }
    let parts: Vec<String> = split_parens(name).iter().map(|p| singular_words(p)).filter(|p| !p.is_empty()).collect();
    if context.iter().map(|c| singular_words(c)).any(|c| parts.iter().any(|p| has_phrase(&c, p))) {
        return false;
    }
    match entity_for(&full) {
        Some(e) => matches!(e.k.as_str(), "game" | "platform" | "event" | "topic"),
        None => format_for(&full).is_none() && full.contains(' ') && !anchors(name).is_empty(),
    }
}

/// A playlist's settings and the titles of all its videos.
pub struct PlaylistMenu<'a> {
    /// The playlist's title, its channel and its main category (not the extra
    /// categories: "PS5 Piracy" there doesn't make every video a PS5 one).
    pub context: &'a [String],
    pub titles: &'a [String],
}

impl PlaylistMenu<'_> {
    /// How many of the playlist's titles name `name`.
    fn named_by(&self, name: &str) -> usize {
        self.titles.iter().filter(|t| names_video(name, &VideoText { title: t, source_tags: &[] })).count()
    }

    fn applies(&self, name: &str, v: &VideoText, counts: &mut HashMap<String, usize>) -> Option<bool> {
        match role(name, self.context) {
            Role::Bucket => None,
            Role::Whole => Some(true),
            Role::ByTitles => {
                let n = *counts.entry(name.to_string()).or_insert_with(|| self.named_by(name));
                // A cast member the odd title names ("Mane 6" in 2 of 44
                // chapters of a pony story) is still in all of it.
                let cast = (n == 0 && unnamed_is_whole(name)) || (cast_member(name) && n * 4 < self.titles.len());
                Some(cast || (n > 0 && n >= self.titles.len()) || names_video(name, v))
            }
        }
    }

    /// The extra categories (of `names`) this video belongs in. One that no
    /// title, or every title, is about stays on all of them.
    pub fn categories(&self, names: &[String], v: &VideoText) -> Vec<String> {
        self.categories_cached(names, v, &mut HashMap::new())
    }

    pub fn categories_cached(&self, names: &[String], v: &VideoText, counts: &mut HashMap<String, usize>) -> Vec<String> {
        names
            .iter()
            .filter(|n| {
                if !category_is_specific(n, self.context) {
                    return true;
                }
                let c = *counts.entry(format!("category:{n}")).or_insert_with(|| self.titles.iter().filter(|t| category_names_video(n, &VideoText { title: t, source_tags: &[] })).count());
                c == 0 || c >= self.titles.len() || category_names_video(n, v)
            })
            .cloned()
            .collect()
    }

    /// The subcategories (of `names`, the playlist's list) this video belongs in.
    pub fn subcategories(&self, names: &[String], v: &VideoText) -> Vec<String> {
        self.subcategories_cached(names, v, &mut HashMap::new())
    }

    pub fn subcategories_cached(&self, names: &[String], v: &VideoText, counts: &mut HashMap<String, usize>) -> Vec<String> {
        if names.len() <= 1 {
            return names.to_vec();
        }
        let (mut specific, mut whole, mut buckets) = (vec![], vec![], vec![]);
        for n in names {
            let r = role(n, self.context);
            match self.applies(n, v, counts) {
                None => buckets.push(n.clone()),
                Some(true) if r == Role::Whole => whole.push(n.clone()),
                Some(true) => {
                    // A ByTitles name nobody / everybody names counts as whole.
                    let c = counts.get(n.as_str()).copied().unwrap_or(0);
                    let cast = (c == 0 && unnamed_is_whole(n)) || (cast_member(n) && c * 4 < self.titles.len());
                    if cast || c >= self.titles.len() || !names_video(n, v) { whole.push(n.clone()) } else { specific.push(n.clone()) }
                }
                Some(false) => {}
            }
        }
        if specific.is_empty() {
            specific = buckets;
        }
        specific.extend(whole);
        specific
    }

    /// The playlist's tags that fit this video, in the library's spelling
    /// where the KB knows the name ("MLP" -> my-little-pony, "Markimoo" ->
    /// markiplier); a bare prefix of a context name ("Mark") is dropped.
    pub fn tags(&self, tags: &[String], v: &VideoText) -> Vec<String> {
        self.tags_cached(tags, v, &mut HashMap::new())
    }

    pub fn tags_cached(&self, tags: &[String], v: &VideoText, counts: &mut HashMap<String, usize>) -> Vec<String> {
        let kb = &*KB;
        let mut out: Vec<String> = vec![];
        let context_words: Vec<String> = self.context.iter().flat_map(|c| singular_words(c).split(' ').map(str::to_string).collect::<Vec<_>>()).collect();
        for t in tags {
            let words = normalize(&t.replace(['-', '_'], " "));
            if words.is_empty() {
                continue;
            }
            let prefix_junk = !words.contains(' ') && words.len() < 6 && context_words.iter().any(|w| w.len() > words.len() && w.starts_with(&words));
            if prefix_junk {
                continue;
            }
            // A KB alias that can't mean anything else: the canonical tag.
            let canon = kb.alias.get(&words).and_then(|ids| (ids.len() == 1).then(|| &kb.entities[ids[0]])).filter(|e| !ambiguous(&words, e)).map(|e| e.t.clone());
            if self.applies(t, v, counts) == Some(true) {
                out.push(canon.unwrap_or_else(|| t.to_lowercase()));
            }
        }
        let mut seen = HashSet::new();
        out.retain(|t| seen.insert(t.to_lowercase()));
        out
    }
}

#[cfg(test)]
/// A post as it is now (for re-placing / re-tagging).
pub struct PostNow<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub filename: &'a str,
    pub tags: &'a [String],
    /// Main category first, then the extra ones.
    pub categories: &'a [String],
    pub subcategories: &'a [String],
}

#[cfg(test)]
fn same(a: &str, b: &str) -> bool {
    tag_of(a) == tag_of(b)
}

#[cfg(test)]
/// The tags this post's last automatic run gave it (to tell them apart from
/// ones a person added since).
fn old_auto(p: &PostNow, learned: &[Learned], max: usize) -> Vec<String> {
    generate(&Input { title: p.title, description: p.description, filename: p.filename, categories: p.categories, subcategories: p.subcategories, ..Default::default() }, learned, max)
}

#[cfg(test)]
/// A playlist post's new (subcategories, tags): the menu entries that fit it,
/// subcategories that aren't from the menu kept, tags a person added kept,
/// stale automatic ones and menu tags that don't fit dropped, fresh
/// automatic tags after.
#[allow(clippy::too_many_arguments)]
pub fn replan(menu: &PlaylistMenu, menu_subs: &[String], menu_cats: &[String], menu_tags: &[String], p: &PostNow, learned: &[Learned], max: usize, max_len: i64, counts: &mut HashMap<String, usize>) -> (Vec<String>, Vec<String>, Vec<String>) {
    let v = VideoText { title: p.title, source_tags: &[] };
    // Main category first, then the menu's extras that fit, then any others.
    let mut cats: Vec<String> = p.categories.iter().take(1).cloned().collect();
    // Only ever taken away: a category someone removed by hand stays removed.
    cats.extend(menu.categories_cached(menu_cats, &v, counts).into_iter().filter(|c| p.categories.iter().skip(1).any(|x| same(x, c))));
    for c in p.categories.iter().skip(1) {
        if !menu_cats.iter().any(|m| same(m, c)) && !cats.iter().any(|x| same(x, c)) {
            cats.push(c.clone());
        }
    }
    let mut subs: Vec<String> = if menu_subs.len() > 1 { menu.subcategories_cached(menu_subs, &v, counts) } else { menu_subs.to_vec() };
    for s in p.subcategories {
        if !menu_subs.iter().any(|m| same(m, s)) && !subs.iter().any(|x| same(x, s)) {
            subs.push(s.clone());
        }
    }
    let picked = menu.tags_cached(menu_tags, &v, counts);
    // Automatic tags from the last run, and ones that just spell out the
    // post's old placement (every video carried all the menu's names).
    let mut stale = old_auto(p, learned, max);
    stale.extend(p.subcategories.iter().chain(p.categories).flat_map(|n| split_parens(n)).map(|n| tag_of(&n)));
    let kept: Vec<String> = p.tags.iter().filter(|t| !menu_tags.iter().any(|m| same(m, t)) && !stale.iter().any(|a| same(a, t))).cloned().collect();
    let mut user = picked;
    user.extend(kept);
    let auto = generate(&Input { title: p.title, description: p.description, filename: p.filename, user_tags: &user, categories: &cats, subcategories: &subs, ..Default::default() }, learned, max);
    // The library's tag style: lowercase (tag search is case-sensitive).
    let user: Vec<String> = user.iter().map(|t| t.to_lowercase()).collect();
    (subs, cats, merge(&user, &auto, &[], max, max_len))
}

// ---- learned vocabulary -----------------------------------------------------------------------------

static LEARNED: LazyLock<Mutex<(Option<std::time::Instant>, Arc<Vec<Learned>>)>> = LazyLock::new(|| Mutex::new((None, Arc::new(vec![]))));

/// Category / subcategory names, as tags (KB names and generic buckets left
/// out); refreshed every 10 minutes.
pub fn learned_from(names: &[String], max_len: usize) -> Vec<Learned> {
    let kb = &*KB;
    let mut out: Vec<Learned> = vec![];
    for n in names {
        for part in split_parens(n) {
            let words = normalize(&part);
            let count = words.split(' ').count();
            if words.len() < 3 || count > 5 || kb.generic.contains(&words) || kb.alias.contains_key(&words) || words.chars().all(|c| c.is_ascii_digit() || c == ' ') || numbered_name(&words) {
                continue;
            }
            // A format's name ("Challenges", "Mods") tags as the format ("challenge").
            let tag = format_for(&singular_words(&part)).unwrap_or_else(|| words.replace(' ', "-"));
            if tag.len() > max_len || out.iter().any(|l| l.words == words) {
                continue;
            }
            out.push(Learned { tag, words });
        }
    }
    out
}

/// "Episode 1", "Part 2", "Season 3", "Vol 4": a place in a series, not a subject.
fn numbered_name(words: &str) -> bool {
    let w: Vec<&str> = words.split(' ').collect();
    w.len() <= 3 && w.last().is_some_and(|x| x.chars().all(|c| c.is_ascii_digit())) && matches!(w[0], "episode" | "ep" | "part" | "pt" | "season" | "chapter" | "vol" | "volume" | "day" | "night" | "week" | "book" | "act")
}

pub async fn learned(app: &crate::app::App) -> Arc<Vec<Learned>> {
    if let Ok(g) = LEARNED.lock() {
        if g.0.is_some_and(|t| t.elapsed().as_secs() < 600) {
            return g.1.clone();
        }
    }
    let rows = app.db.all("SELECT name FROM categories UNION SELECT name FROM subcategories", &[]).await;
    let names: Vec<String> = rows.iter().filter_map(|r| r["name"].as_str().map(str::to_string)).collect();
    let v = Arc::new(learned_from(&names, app.settings.max_tag_length.max(8) as usize));
    if let Ok(mut g) = LEARNED.lock() {
        *g = (Some(std::time::Instant::now()), v.clone());
    }
    v
}

/// Forget the vocabulary (a category was just made or renamed).
pub fn refresh() {
    if let Ok(mut g) = LEARNED.lock() {
        g.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn tags_for(title: &str) -> Vec<String> {
        generate(&Input { title, ..Default::default() }, &[], 12)
    }

    /// NYX_AUTOTAG_SAMPLE=titles.tsv (title, category, subcategory, tags) NYX_AUTOTAG_NAMES=names.txt
    /// cargo test -p nyxframe autotag::tests::dry_run -- --ignored --nocapture
    #[test]
    #[ignore]
    fn dry_run() {
        let (Ok(sample), Ok(names)) = (std::env::var("NYX_AUTOTAG_SAMPLE"), std::env::var("NYX_AUTOTAG_NAMES")) else { return };
        let names: Vec<String> = std::fs::read_to_string(names).unwrap().lines().map(str::to_string).collect();
        let learned = learned_from(&names, 32);
        println!("learned {} names", learned.len());
        for l in std::fs::read_to_string(sample).unwrap().lines() {
            let f: Vec<&str> = l.split('\t').collect();
            let (cats, subs) = (s(&[f.get(1).copied().unwrap_or("")]), s(&[f.get(2).copied().unwrap_or("")]));
            let t = generate(&Input { title: f[0], categories: &cats, subcategories: &subs, ..Default::default() }, &learned, 12);
            println!("{}\n    [{} / {}] now {}\n    -> {}", f[0], cats[0], subs[0], f.get(3).unwrap_or(&""), t.join(", "));
        }
    }

    #[test]
    fn playlist_menu_mankaroy() {
        let subs = s(&["New Super Mario Bros Wii", "Challenges", "Mods", "Entertainment", "Donkey Kong Bananza", "Mario Kart", "Luigi's Mansion", "Nintendo Switch Directs", "Wii Sports"]);
        let titles = s(&[
            "New Super Mario Bros Wii 4 Player Speedrun is DUMB", "New super mario bros wii's best super skill.", "Mario Kart Wii, but the tracks are upside down",
            "Mario Kart DS, but with a steering wheel", "the koopa dance challenge is actual bullsh*t.", "Thanks for everything.", "F**K WII SPORTS",
            "I Played Wii Sports Resort For The First Time", "The True End of Donkey Kong Bananza was ELITE.", "Luigi's Mansion 2 HD is pretty damn fun :)",
            "Was Nintendo's E3 2021 Direct ANY Good?", "The worst Mario rom hack of 2025.", "New super luigi u, but if I die the video ends.", "Cooking Mama is not what I used to remember...",
            "Saving Every Toad in Modded Mario Bros Wii",
        ]);
        let ctx = s(&["Mankaroy", "Mankaroy"]);
        let m = PlaylistMenu { context: &ctx, titles: &titles };
        let pick = |t: &str| m.subcategories(&subs, &VideoText { title: t, source_tags: &[] });
        assert_eq!(pick("New Super Mario Bros Wii 4 Player Speedrun is DUMB"), s(&["New Super Mario Bros Wii"]));
        assert_eq!(pick("New super mario bros wii's best super skill."), s(&["New Super Mario Bros Wii"]));
        assert_eq!(pick("Saving Every Toad in Modded Mario Bros Wii"), s(&["New Super Mario Bros Wii"]));
        assert_eq!(pick("Mario Kart DS, but with a steering wheel"), s(&["Mario Kart"]));
        assert_eq!(pick("the koopa dance challenge is actual bullsh*t."), s(&["Challenges"]));
        assert_eq!(pick("New super luigi u, but if I die the video ends."), s(&["Challenges"]));
        assert_eq!(pick("The worst Mario rom hack of 2025."), s(&["Mods"]));
        assert_eq!(pick("I Played Wii Sports Resort For The First Time"), s(&["Wii Sports"]));
        assert_eq!(pick("Luigi's Mansion 2 HD is pretty damn fun :)"), s(&["Luigi's Mansion"]));
        assert_eq!(pick("The True End of Donkey Kong Bananza was ELITE."), s(&["Donkey Kong Bananza"]));
        assert_eq!(pick("Was Nintendo's E3 2021 Direct ANY Good?"), s(&["Nintendo Switch Directs"]));
        let learned = learned_from(&subs, 32);
        let t = generate(&Input { title: "We failed the WEAKEST Try Not to Laugh challenge", subcategories: &s(&["Challenges"]), ..Default::default() }, &learned, 12);
        assert!(t.contains(&"challenge".to_string()) && !t.contains(&"challenges".to_string()), "{t:?}");
        assert_eq!(pick("Thanks for everything."), s(&["Entertainment"]));
        assert_eq!(pick("Cooking Mama is not what I used to remember..."), s(&["Entertainment"]));
    }

    #[test]
    fn playlist_menu_whole_playlist_names_stay() {
        // Nekopara: Noble (a co-host) and Catgirls describe every video.
        let titles = s(&["LET'S FLIP OUR SKIRTS FOR MASTER! - Ep 8 - Nekopara", "BATH TIME WITH NEKOS! - Ep 10 - Nekopara", "Chocola's big day - Ep 2"]);
        let ctx = s(&["Nekopara Vol 0", "Lost Pause", "Nekopara Vol 0"]);
        let m = PlaylistMenu { context: &ctx, titles: &titles };
        let got = m.subcategories(&s(&["Noble", "Nekopara", "Catgirls", "Chocola", "Vanilla"]), &VideoText { title: "BATH TIME WITH NEKOS! - Ep 10 - Nekopara", source_tags: &[] });
        // Cast names stay on every episode, even the ones a title names.
        assert_eq!(got, s(&["Noble", "Nekopara", "Catgirls", "Chocola", "Vanilla"]));
        // MODDED WARFARE: PS5 only on PS5 videos; Console Piracy (no title says it) everywhere.
        let titles = s(&["New etaHEN 1.9b Released for PS5", "How to burn XGD2 and older Xbox 360 games", "PS5 Jailbreak News: Umtx release", "How to Jailbreak the PS3 on 4.90"]);
        let ctx = s(&["MODDED WARFARE", "MODDED WARFARE"]);
        let m = PlaylistMenu { context: &ctx, titles: &titles };
        let subs = s(&["PS5", "Jailbreak News", "Console Piracy"]);
        assert_eq!(m.subcategories(&subs, &VideoText { title: "How to burn XGD2 and older Xbox 360 games", source_tags: &[] }), s(&["Console Piracy"]));
        assert_eq!(m.subcategories(&subs, &VideoText { title: "PS5 Jailbreak News: Umtx release", source_tags: &[] }), s(&["PS5", "Jailbreak News", "Console Piracy"]));
        let cats = s(&["Jailbreaks", "PS5 Piracy", "Console Jailbreaks"]);
        assert_eq!(m.categories(&cats, &VideoText { title: "How to Jailbreak the PS3 on 4.90", source_tags: &[] }), s(&["Jailbreaks", "Console Jailbreaks"]));
        assert_eq!(m.categories(&cats, &VideoText { title: "New etaHEN 1.9b Released for PS5", source_tags: &[] }), s(&["PS5 Piracy"]));
        assert_eq!(m.categories(&cats, &VideoText { title: "PS5 Jailbreak News: Umtx release", source_tags: &[] }), cats);
        // Broad shelves stay: franchises, genres, formats, people.
        let m = PlaylistMenu { context: &s(&["Sega in FNAF", "Sega In FNAF"]), titles: &s(&["Five Nights at Silver's", "Sonic.exe Nights"]) };
        let cats = s(&["FNAF", "Five Night's At Freddy's", "RadicalSoda", "Horror", "Parodies/Voiceovers"]);
        assert_eq!(m.categories(&cats, &VideoText { title: "Sonic.exe Nights", source_tags: &[] }), cats);
    }

    #[test]
    fn playlist_tags() {
        let titles = s(&["Markiplier Makes: NAIL ART", "Markiplier Makes: Cake", "Markiplier Makes: LEGO"]);
        let ctx = s(&["Markiplier Makes", "Markiplier", "Markiplier"]);
        let m = PlaylistMenu { context: &ctx, titles: &titles };
        let tags = s(&["Markiplier", "Markimoo", "Mark", "Food"]);
        assert_eq!(m.tags(&tags, &VideoText { title: "Markiplier Makes: NAIL ART", source_tags: &[] }), s(&["markiplier"]));
        assert_eq!(m.tags(&tags, &VideoText { title: "Markiplier Makes: Pancakes", source_tags: &[] }), s(&["markiplier", "food"]));
        let m3 = PlaylistMenu { context: &s(&["MODDED WARFARE"]), titles: &s(&["PS5 Jailbreak News: Umtx", "Halo 3 Aimbot Trolling (2012)", "PS4 GoldHEN released"]) };
        assert_eq!(m3.tags(&s(&["PS5", "Jailbreak-News"]), &VideoText { title: "Halo 3 Aimbot Trolling (2012)", source_tags: &[] }), Vec::<String>::new());
        assert_eq!(m.tags(&tags, &VideoText { title: "Markiplier Makes: Cake", source_tags: &[] }), s(&["markiplier", "food"]));
        let m2 = PlaylistMenu { context: &s(&["StarlyCookie"]), titles: &s(&["Rarity steals the MASTER EMERALD"]) };
        assert_eq!(m2.tags(&s(&["MLP", "AI", "Hasbro"]), &VideoText { title: "Rarity steals the MASTER EMERALD", source_tags: &[] }), s(&["my-little-pony", "ai", "hasbro"]));
    }

    /// Re-places playlist posts exported from the DB (see rust/TODO.md):
    /// NYX_PLACEMENT_PLAYLISTS=playlists.jsonl ({id, title, cats, subs, tags, titles}),
    /// NYX_PLACEMENT_SAMPLE=posts.jsonl ({import, id, title, tags, cats, subs}),
    /// NYX_AUTOTAG_NAMES=names.txt, optional NYX_PLACEMENT_OUT=plan.jsonl ({id, cats, subs, tags});
    /// cargo test -p nyxframe autotag::tests::placement_dry_run -- --ignored --nocapture
    #[test]
    #[ignore]
    fn placement_dry_run() {
        let (Ok(lists), Ok(sample), Ok(names)) = (std::env::var("NYX_PLACEMENT_PLAYLISTS"), std::env::var("NYX_PLACEMENT_SAMPLE"), std::env::var("NYX_AUTOTAG_NAMES")) else { return };
        let names: Vec<String> = std::fs::read_to_string(names).unwrap().lines().map(str::to_string).collect();
        let learned = learned_from(&names, 32);
        let strs = |v: &serde_json::Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect() };
        let lists: HashMap<i64, serde_json::Value> = std::fs::read_to_string(lists).unwrap().lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).map(|v| (v["id"].as_i64().unwrap(), v)).collect();
        let mut counts: HashMap<i64, HashMap<String, usize>> = HashMap::new();
        let mut out = String::new();
        for l in std::fs::read_to_string(sample).unwrap().lines() {
            let r: serde_json::Value = serde_json::from_str(l).unwrap();
            let pid = r["import"].as_i64().unwrap_or(0);
            let p = &lists[&pid];
            let (pcats, psubs, titles) = (strs(&p["cats"]), strs(&p["subs"]), strs(&p["titles"]));
            let ptags: Vec<String> = p["tags"].as_str().unwrap_or("").split([',', '\n']).map(|x| x.trim().trim_start_matches('#').to_string()).filter(|x| !x.is_empty()).collect();
            let ctx: Vec<String> = [p["title"].as_str().unwrap_or("").to_string()].into_iter().chain(pcats.first().cloned()).collect();
            let menu = PlaylistMenu { context: &ctx, titles: &titles };
            let (tags, cats, subs) = (strs(&r["tags"]), strs(&r["cats"]), strs(&r["subs"]));
            let title = r["title"].as_str().unwrap_or("");
            let post = PostNow { title, description: "", filename: "", tags: &tags, categories: &cats, subcategories: &subs };
            let pextra: Vec<String> = pcats.iter().skip(1).cloned().collect();
            let (ns, nc, nt) = replan(&menu, &psubs, &pextra, &ptags, &post, &learned, 12, 32, counts.entry(pid).or_default());
            println!("{} | {}\n    cats {:?}\n      -> {:?}\n    subs {:?}\n      -> {:?}\n    tags {:?}\n      -> {:?}", r["id"], title, cats, nc, subs, ns, tags, nt);
            out.push_str(&serde_json::json!({ "id": r["id"], "cats": nc, "subs": ns, "tags": nt }).to_string());
            out.push('\n');
        }
        if let Ok(path) = std::env::var("NYX_PLACEMENT_OUT") {
            std::fs::write(path, out).unwrap();
        }
    }

    #[test]
    fn kb_is_consistent() {
        let kb = &*KB;
        for e in &kb.entities {
            for t in e.i.iter().chain(&e.c) {
                assert!(kb.by_tag.contains_key(t), "{} refers to unknown {t}", e.t);
            }
            assert_eq!(e.t, e.t.to_lowercase(), "{}", e.t);
        }
    }

    #[test]
    fn markiplier() {
        let t = generate(&Input { title: "GOLDEN FREDDY'S SECRETS | Joy of Creation: Story Mode - Part 7", channel: "Markiplier", ..Default::default() }, &[], 12);
        assert_eq!(&t[..1], &s(&["markiplier"])[..]);
        for want in ["the-joy-of-creation", "golden-freddy", "five-nights-at-freddys", "fnaf-fan-game", "lets-play"] {
            assert!(t.contains(&want.to_string()), "{want} missing from {t:?}");
        }
        let t = tags_for("Markiplier Makes: NAIL ART");
        assert_eq!(&t[..2], &s(&["markiplier", "markiplier-makes"])[..]);
        assert!(!t.contains(&"food".to_string()));
    }

    #[test]
    fn kpop_demon_hunters() {
        let t = tags_for("KPop Demon Hunters - Golden (Official Lyric Video) | Huntrix");
        for want in ["kpop-demon-hunters", "huntrix", "golden-kpop-demon-hunters", "lyrics"] {
            assert!(t.contains(&want.to_string()), "{want} missing from {t:?}");
        }
        // Rumi / Mira / Zoey alone mean nothing...
        assert!(tags_for("Mira and Zoey go shopping").is_empty());
        // ...but with the film named they are the Huntrix members.
        let t = tags_for("Rumi, Mira and Zoey | K-Pop Demon Hunters edit");
        for want in ["rumi", "mira", "zoey", "huntrix", "kpop-demon-hunters", "netflix"] {
            assert!(t.contains(&want.to_string()), "{want} missing from {t:?}");
        }
        // A placement name gives the context too.
        let t = generate(&Input { title: "Rumi fan art", categories: &s(&["KPOP Demon Hunters (Huntrix)"]), ..Default::default() }, &[], 12);
        assert!(t.contains(&"rumi".to_string()) && t.contains(&"kpop-demon-hunters".to_string()), "{t:?}");
    }

    #[test]
    fn date_a_live() {
        let t = tags_for("Kurumi Tokisaki - Date A Live V opening");
        assert!(t.contains(&"kurumi-tokisaki".to_string()) && t.contains(&"date-a-live".to_string()), "{t:?}");
        assert!(tags_for("Kurumi Tokisaki cosplay").contains(&"date-a-live".to_string()));
        assert!(tags_for("Kurumi").is_empty());
        let t = tags_for("Tohka and Kotori");
        assert!(t.contains(&"tohka-yatogami".to_string()) && t.contains(&"kotori-itsuka".to_string()), "{t:?}");
    }

    #[test]
    fn sonic_and_dragon_ball() {
        let t = tags_for("Sonic X Shadow Generations - Shadow vs Metal Sonic");
        for want in ["sonic-the-hedgehog", "shadow-the-hedgehog", "metal-sonic", "sega"] {
            assert!(t.contains(&want.to_string()), "{want} missing from {t:?}");
        }
        assert!(!tags_for("Shadow of the Colossus").contains(&"shadow-the-hedgehog".to_string()));
        let t = tags_for("Goku vs Vegeta | Dragon Ball Sparking Zero");
        for want in ["dragon-ball", "son-goku", "vegeta"] {
            assert!(t.contains(&want.to_string()), "{want} missing from {t:?}");
        }
        assert!(!tags_for("Cell biology explained").contains(&"cell".to_string()));
        assert!(tags_for("Perfect Cell returns | DBZ").contains(&"cell".to_string()));
    }

    #[test]
    fn learned_vocabulary_and_user_tags() {
        let learned = learned_from(&s(&["Tattletail", "The Joy Of Creation", "Markiplier Reviews Stuff", "Videos", "Portal", "Palu n' Sora: Land For Lease"]), 32);
        // KB names (tattletail, the joy of creation) and generic buckets aren't learned twice.
        assert!(learned.iter().all(|l| l.words != "tattletail" && l.words != "videos"));
        let t = generate(&Input { title: "I \"Eat\" Every Flavor of Takis", subcategories: &s(&["Markiplier Reviews Stuff"]), categories: &s(&["Markiplier"]), ..Default::default() }, &learned, 12);
        assert_eq!(t, s(&["markiplier", "markiplier-reviews-stuff", "food"]));
        let learned2 = learned_from(&s(&["Episode 1", "My Little Portal"]), 32);
        assert!(learned2.iter().all(|l| l.words != "episode 1"));
        let t = generate(&Input { title: "My Little Portal: Episode 1 (HD)", ..Default::default() }, &learned2, 12);
        assert!(!t.contains(&"lets-play".to_string()), "{t:?}");
        assert!(generate(&Input { title: "Sakura Angels Ep. 8: The Biggest One", ..Default::default() }, &learned2, 12).contains(&"lets-play".to_string()));
        assert!(!generate(&Input { title: "(EP 1) Full PS3 Jailbreak Tutorial", categories: &s(&["Minecraft"]), ..Default::default() }, &[], 12).contains(&"lets-play".to_string()));
        let t = tags_for("EVERYTHING BURNS | Joy of Creation: Story Mode - Part 5 (ENDING?)");
        assert!(t.iter().position(|x| x == "five-nights-at-freddys") < t.iter().position(|x| x == "scottgames"), "{t:?}");
        // A one-word learned name doesn't fire from a title...
        assert!(!generate(&Input { title: "A portal to nowhere", ..Default::default() }, &learned, 12).contains(&"portal".to_string()));
        // User tags lead, are kept as typed, and aren't repeated.
        let auto = tags_for("Sonic Mania speedrun");
        let m = merge(&s(&["Sonic-the-Hedgehog", "my-run"]), &auto, &[], 12, 32);
        assert_eq!(&m[..2], &s(&["Sonic-the-Hedgehog", "my-run"])[..]);
        assert_eq!(m.iter().filter(|t| t.eq_ignore_ascii_case("sonic-the-hedgehog")).count(), 1);
        assert!(m.contains(&"speedrun".to_string()));
    }

    #[test]
    fn source_tags_only_known_entities() {
        let t = generate(&Input { title: "WHY IS THIS GAME SO SCARY!? | Tattletail #1", source_tags: &s(&["markiplier", "tattletail", "scary", "funny", "Mark", "Markimoo", "horror game"]), ..Default::default() }, &[], 12);
        assert!(t.contains(&"tattletail".to_string()) && t.contains(&"lets-play".to_string()) && t.contains(&"markiplier".to_string()));
        assert!(!t.iter().any(|x| x == "mark" || x == "markimoo" || x == "funny"));
    }
}
