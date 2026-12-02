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
    /// Named in the title (or file name) itself.
    titled: bool,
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
                    hits.push(Hit { tag: e.t.clone(), titled: field == Field::Title, rank: rank_of(&e.k), order, needs, implies: e.i.clone() });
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
                        hits.push(Hit { tag: l.tag.clone(), titled: field == Field::Title, rank: rank_of("learned"), order, needs: vec![], implies: vec![] });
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
    let named_game = accepted.iter().map(|&n| &hits[n]).any(|h| kb.by_tag.get(&h.tag).is_some_and(|&i| matches!(kb.entities[i].k.as_str(), "game" | "franchise" | "series")) || (h.titled && h.rank == rank_of("learned")));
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
    if ((numbered && named_game) || (episode && known_game)) && !tutorial {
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
            let tag = words.replace(' ', "-");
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
        assert_eq!(t, s(&["markiplier", "markiplier-reviews-stuff"]));
        let learned2 = learned_from(&s(&["Episode 1", "Sakura Angels", "My Little Portal"]), 32);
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
