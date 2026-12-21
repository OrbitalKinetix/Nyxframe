//! Upload-form rules, shared by the server (which enforces them) and the
//! website (compiled to WebAssembly in `web`, so the form can apply
//! the same rules while someone types).
//!
//! - [`title_from_filename`]: a clean title prefill from a file's name.
//! - [`clean_text`]: one space between words, no stray control characters.
//! - [`name_key`]: when two category or subcategory names are the same.
//! - [`clashes`]: names used twice in one upload.
//! - [`rank`]: which dropdown options match what's typed, best first.
//! - [`Batch`]: the bulk-upload queue (fill each file in turn, then send
//!   them in the order they were picked).
//! - [`look`]: appearance choices and how saved settings become page
//!   attributes and CSS variables (server render + live preview).
//! - [`notice`]: what a notification says (push, pages, website, apps).

pub mod look;
pub mod metastrip;
pub mod notice;

/// "75", "1:15" or "0:01:15.5" as seconds (trim points typed by hand).
/// None for anything else, including more than three parts.
pub fn parse_clock(t: &str) -> Option<f64> {
    let t = t.trim();
    if t.is_empty() || t.split(':').count() > 3 || t.len() > 20 {
        return None;
    }
    let mut sec = 0.0;
    for part in t.split(':') {
        sec = sec * 60.0 + part.trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0)?;
    }
    Some(sec)
}

#[cfg(test)]
mod clock_tests {
    #[test]
    fn clocks() {
        assert_eq!(super::parse_clock("75"), Some(75.0));
        assert_eq!(super::parse_clock("1:15"), Some(75.0));
        assert_eq!(super::parse_clock("0:01:15.5"), Some(75.5));
        assert_eq!(super::parse_clock("1:2:3:4"), None);
        assert_eq!(super::parse_clock("-3"), None);
        assert_eq!(super::parse_clock("NaN"), None);
        assert_eq!(super::parse_clock(""), None);
    }
}

/// Longest title the server stores.
pub const TITLE_MAX: usize = 160;
/// Categories one post can be listed in: the main one plus six more.
pub const MAX_CATEGORIES: usize = 7;
/// Subcategories one post can have (under its main category).
pub const MAX_SUBCATEGORIES: usize = 10;

/// Cuts `s` to at most `n` bytes on a character boundary.
pub fn cut(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut end = n;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Collapses every run of whitespace (including non-breaking and other
/// Unicode spaces, tabs and newlines) to one plain space, drops control
/// and zero-width characters, and trims the ends.
pub fn clean_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() || c == '\u{3000}' {
            space = true;
        } else if c.is_control() || matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}') {
            continue;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    out
}

/// Text that keeps its line breaks: each line cleaned like
/// [`clean_text`], at most one blank line in a row, no blank lines at the
/// ends.
pub fn clean_multiline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        let l = clean_text(line);
        if l.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(&l);
    }
    out
}

/// A title cleaned the way the server stores it: one space between words,
/// at most [`TITLE_MAX`] bytes.
pub fn clean_title(s: &str) -> String {
    let t = clean_text(s);
    cut(&t, TITLE_MAX).trim_end().to_string()
}

fn strip_extension(stem: &str) -> &str {
    match stem.rfind('.') {
        Some(i) if i > 0 => {
            let ext = &stem[i + 1..];
            if (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && !ext.chars().all(|c| c.is_ascii_digit()) {
                &stem[..i]
            } else {
                stem
            }
        }
        _ => stem,
    }
}

/// Drops a trailing download id in brackets, like yt-dlp's
/// "Title [dQw4w9WgXcQ]" or "Title (1)" from a browser's duplicate save.
fn strip_trailing_noise(s: &str) -> &str {
    let t = s.trim_end();
    if let Some(open) = t.rfind('[') {
        let inner = &t[open + 1..];
        if let Some(id) = inner.strip_suffix(']') {
            if (6..=20).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && id.chars().any(|c| c.is_ascii_digit() || c.is_ascii_uppercase()) {
                return t[..open].trim_end();
            }
        }
    }
    if let Some(open) = t.rfind('(') {
        let inner = &t[open + 1..];
        if let Some(n) = inner.strip_suffix(')') {
            if (1..=2).contains(&n.len()) && n.chars().all(|c| c.is_ascii_digit()) && open > 0 && t[..open].ends_with(' ') {
                return t[..open].trim_end();
            }
        }
    }
    t
}

fn decode_percent_spaces(s: &str) -> String {
    s.replace("%20", " ")
}

/// A title prefill from a file's name: the extension goes, underscores
/// become spaces, words joined only by dots or dashes ("my-cool-clip",
/// "My.Cool.Clip") are split, and every run of spaces becomes one space.
/// A spaced dash ("Artist - Song") stays as it is.
pub fn title_from_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = strip_extension(base.trim());
    let mut s = decode_percent_spaces(stem).replace('_', " ");
    s = strip_trailing_noise(&s).to_string();
    let has_space = s.chars().any(char::is_whitespace);
    if !has_space {
        let dots = s.matches('.').count();
        let dashes = s.matches('-').count();
        if dots >= 1 && dots >= dashes {
            s = s.replace('.', " ");
        }
        if dashes >= 1 {
            s = s.replace('-', " ");
        }
    }
    let t = clean_text(&s);
    let t = t.trim_matches(|c: char| matches!(c, '-' | '–' | '—' | '.' | ',' | ' ' | '_'));
    clean_title(t)
}

/// The key two names are compared by: "Final Fantasy", "final  fantasy"
/// and "final-fantasy" are the same name. Letters in any script count;
/// everything else separates words.
pub fn name_key(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut dash = false;
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Two names that count as the same category or subcategory.
pub fn same_name(a: &str, b: &str) -> bool {
    let (ka, kb) = (name_key(a), name_key(b));
    !ka.is_empty() && ka == kb
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Category,
    Subcategory,
}

/// One name used twice in an upload: `second` repeats `first` (positions
/// in the list they came from).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clash {
    pub kind: Kind,
    pub first: usize,
    pub second: usize,
    pub name: String,
}

impl Clash {
    pub fn message(&self) -> String {
        match self.kind {
            Kind::Category => format!("\u{201c}{}\u{201d} is already one of this post's categories. Pick a different one.", self.name),
            Kind::Subcategory => format!("\u{201c}{}\u{201d} is already one of this post's subcategories. Pick a different one.", self.name),
        }
    }
}

fn dupes(kind: Kind, names: &[String], out: &mut Vec<Clash>) {
    for (j, b) in names.iter().enumerate() {
        if name_key(b).is_empty() {
            continue;
        }
        if let Some(i) = names[..j].iter().position(|a| same_name(a, b)) {
            out.push(Clash { kind, first: i, second: j, name: clean_text(&names[i]) });
        }
    }
}

/// Every name used twice: categories (main first, then the extra ones) and
/// subcategories. Blank entries are ignored.
pub fn clashes(categories: &[String], subcategories: &[String]) -> Vec<Clash> {
    let mut out = Vec::new();
    dupes(Kind::Category, categories, &mut out);
    dupes(Kind::Subcategory, subcategories, &mut out);
    out
}

/// The first problem with an upload's placement, as a sentence.
pub fn placement_error(categories: &[String], subcategories: &[String]) -> Option<String> {
    let filled = categories.iter().filter(|c| !name_key(c).is_empty()).count();
    if filled > MAX_CATEGORIES {
        return Some(format!("A post can be in at most {MAX_CATEGORIES} categories."));
    }
    let subs = subcategories.iter().filter(|c| !name_key(c).is_empty()).count();
    if subs > MAX_SUBCATEGORIES {
        return Some(format!("A post can have at most {MAX_SUBCATEGORIES} subcategories."));
    }
    clashes(categories, subcategories).first().map(Clash::message)
}

/// Whether `needle`'s characters appear in order in `hay`.
fn subsequence(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}

/// Indices of the options that match `query`, best first, at most
/// `limit`: exact name, then names starting with it, then a word starting
/// with it, then containing it, then its letters in order. Ties keep the
/// options' own order. An empty query lists the first `limit`.
pub fn rank(query: &str, options: &[String], limit: usize) -> Vec<u32> {
    let q = clean_text(query).to_lowercase();
    if q.is_empty() {
        return (0..options.len().min(limit) as u32).collect();
    }
    let qk = name_key(&q);
    let mut scored: Vec<(u8, usize)> = options
        .iter()
        .enumerate()
        .filter_map(|(i, o)| {
            let low = clean_text(o).to_lowercase();
            let score = if low == q || (!qk.is_empty() && name_key(&low) == qk) {
                0
            } else if low.starts_with(&q) {
                1
            } else if low.split(|c: char| !c.is_alphanumeric()).any(|w| !w.is_empty() && w.starts_with(&q)) {
                2
            } else if low.contains(&q) {
                3
            } else if q.chars().count() >= 2 && subsequence(&q.replace(' ', ""), &low) {
                4
            } else {
                return None;
            };
            Some((score, i))
        })
        .collect();
    scored.sort();
    scored.into_iter().take(limit).map(|(_, i)| i as u32).collect()
}

/// The bulk-upload queue. Files are kept in the order they were picked;
/// each gets its own details (opaque to this type: the page stores what
/// its form holds), and uploading starts only when every file is filled
/// in, first to last.
#[derive(Debug, Default, Clone)]
pub struct Batch {
    details: Vec<Option<String>>,
    current: usize,
}

impl Batch {
    pub fn new(count: usize) -> Batch {
        Batch { details: vec![None; count], current: 0 }
    }
    pub fn len(&self) -> usize {
        self.details.len()
    }
    pub fn is_empty(&self) -> bool {
        self.details.is_empty()
    }
    /// The file whose details are on screen.
    pub fn current(&self) -> usize {
        self.current
    }
    pub fn select(&mut self, index: usize) -> bool {
        if index < self.details.len() {
            self.current = index;
            true
        } else {
            false
        }
    }
    /// Store a file's details (marks it filled in).
    pub fn save(&mut self, index: usize, details: String) {
        if let Some(d) = self.details.get_mut(index) {
            *d = Some(details);
        }
    }
    /// Forget a file's details (back to not filled in).
    pub fn clear(&mut self, index: usize) {
        if let Some(d) = self.details.get_mut(index) {
            *d = None;
        }
    }
    pub fn details(&self, index: usize) -> Option<&str> {
        self.details.get(index).and_then(|d| d.as_deref())
    }
    pub fn is_filled(&self, index: usize) -> bool {
        self.details.get(index).is_some_and(Option::is_some)
    }
    pub fn filled_count(&self) -> usize {
        self.details.iter().filter(|d| d.is_some()).count()
    }
    pub fn all_filled(&self) -> bool {
        !self.details.is_empty() && self.details.iter().all(Option::is_some)
    }
    /// The next file still to fill in after `after` (wrapping round), or
    /// None when all are done.
    pub fn next_unfilled(&self, after: usize) -> Option<usize> {
        let n = self.details.len();
        (1..=n).map(|k| (after + k) % n).find(|i| self.details[*i].is_none())
    }
    /// Save the current file and move to the next one to fill in. Returns
    /// the new current file, or None when every file is filled in.
    pub fn advance(&mut self, details: String) -> Option<usize> {
        let at = self.current;
        self.save(at, details);
        let next = self.next_unfilled(at)?;
        self.current = next;
        Some(next)
    }
    /// Remove a file from the batch.
    pub fn remove(&mut self, index: usize) {
        if index >= self.details.len() {
            return;
        }
        self.details.remove(index);
        if self.current > index || self.current >= self.details.len() {
            self.current = self.current.saturating_sub(1);
        }
    }
    /// The upload order: the order the files were picked in.
    pub fn order(&self) -> Vec<usize> {
        (0..self.details.len()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn titles_have_single_spaces() {
        assert_eq!(title_from_filename("My Cool Video.mp4"), "My Cool Video");
        assert_eq!(title_from_filename("Artist - Song Name.mp4"), "Artist - Song Name");
        assert_eq!(title_from_filename("Artist_-_Song_Name.mov"), "Artist - Song Name");
        assert_eq!(title_from_filename("my-cool-clip.webm"), "my cool clip");
        assert_eq!(title_from_filename("My.Cool.Clip.2024.mkv"), "My Cool Clip 2024");
        assert_eq!(title_from_filename("Spider-Man  No   Way Home.mp4"), "Spider-Man No Way Home");
        assert_eq!(title_from_filename("a__b___c.png"), "a b c");
        assert_eq!(title_from_filename("Some\u{00a0}Thing\u{2009}Here.jpg"), "Some Thing Here");
        assert_eq!(title_from_filename("Never Gonna Give You Up [dQw4w9WgXcQ].mp4"), "Never Gonna Give You Up");
        assert_eq!(title_from_filename("Holiday clip (1).mp4"), "Holiday clip");
        assert_eq!(title_from_filename("/home/me/Videos/Trip_2024.mp4"), "Trip 2024");
        assert_eq!(title_from_filename("C:\\clips\\Trip - Day 1.mp4"), "Trip - Day 1");
        assert_eq!(title_from_filename("My%20Video.mp4"), "My Video");
        assert_eq!(title_from_filename("version 1.2.mp4"), "version 1.2");
        assert_eq!(title_from_filename("-_-.mp4"), "");
        for name in ["A - B - C.mp4", "x _ y _ z.mp4", "a\t\tb.mov", "  lead  trail  .mp4"] {
            assert!(!title_from_filename(name).contains("  "), "{name}");
        }
    }

    #[test]
    fn long_titles_are_cut_on_a_char_boundary() {
        let long = "é".repeat(200);
        let t = title_from_filename(&format!("{long}.mp4"));
        assert!(t.len() <= TITLE_MAX && t.chars().all(|c| c == 'é'));
        assert_eq!(clean_title("  two   spaces\n\nhere "), "two spaces here");
        assert_eq!(clean_multiline("\n 0:00  Intro\r\n1:00 End\n\n\n\nThanks  \n"), "0:00 Intro\n1:00 End\n\nThanks");
    }

    #[test]
    fn names_compare_by_key() {
        assert!(same_name("Final Fantasy", "final  fantasy"));
        assert!(same_name("Final Fantasy", "final-fantasy"));
        assert!(same_name("Cloud Strife!", "cloud strife"));
        assert!(!same_name("Final Fantasy", "Final Fantasy VII"));
        assert!(!same_name("", ""));
        assert!(same_name("鬼滅の刃", "鬼滅の刃 "));
        assert!(!same_name("鬼滅の刃", "進撃の巨人"));
    }

    #[test]
    fn finds_repeated_names() {
        let c = clashes(&v(&["Anime", "Games", "anime"]), &v(&["Naruto", "", "naruto ", "Kakashi"]));
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].kind, c[0].first, c[0].second), (Kind::Category, 0, 2));
        assert_eq!((c[1].kind, c[1].first, c[1].second), (Kind::Subcategory, 0, 2));
        assert!(placement_error(&v(&["Anime", "Games"]), &v(&["Naruto", "Kakashi"])).is_none());
        assert!(placement_error(&v(&["Anime", "", ""]), &v(&[])).is_none());
        assert!(placement_error(&v(&["A", "B", "C", "D", "E", "F", "G"]), &v(&[])).is_none());
        assert!(placement_error(&v(&["A", "B", "C", "D", "E", "F", "G", "H"]), &v(&[])).unwrap().contains("at most 7"));
        let ten: Vec<String> = (0..10).map(|i| format!("S{i}")).collect();
        assert!(placement_error(&v(&["A"]), &ten).is_none());
        let eleven: Vec<String> = (0..11).map(|i| format!("S{i}")).collect();
        assert!(placement_error(&v(&["A"]), &eleven).unwrap().contains("at most 10 subcategories"));
        assert!(placement_error(&v(&["Anime", "ANIME"]), &v(&[])).unwrap().contains("Anime"));
    }

    #[test]
    fn ranks_suggestions() {
        let opts = v(&["Desktop Backgrounds", "Anime", "Animals", "Final Fantasy", "Fan Art", "Games"]);
        assert_eq!(rank("anim", &opts, 10), vec![1, 2]);
        assert_eq!(rank("anime", &opts, 10)[0], 1);
        assert_eq!(rank("fant", &opts, 10), vec![3, 4]);
        assert_eq!(rank("back", &opts, 10), vec![0]);
        assert_eq!(rank("ff", &opts, 10), vec![3]);
        assert_eq!(rank("", &opts, 3), vec![0, 1, 2]);
        assert!(rank("zzz", &opts, 10).is_empty());
    }

    #[test]
    fn batch_fills_each_file_then_keeps_pick_order() {
        let mut b = Batch::new(3);
        assert_eq!(b.current(), 0);
        assert_eq!(b.advance("a".into()), Some(1));
        assert_eq!(b.advance("b".into()), Some(2));
        assert!(!b.all_filled());
        assert_eq!(b.advance("c".into()), None);
        assert!(b.all_filled());
        assert_eq!(b.order(), vec![0, 1, 2]);
        assert_eq!(b.details(1), Some("b"));
        b.clear(1);
        assert_eq!(b.next_unfilled(2), Some(1));
        b.select(1);
        assert_eq!(b.advance("b2".into()), None);
        b.remove(0);
        assert_eq!(b.len(), 2);
        assert_eq!(b.details(0), Some("b2"));
    }
}


/// A `#rrggbb` colour, or None (only that shape goes into a style attribute).
pub fn safe_hex_color(c: &str) -> Option<&str> {
    let c = c.trim();
    (c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())).then_some(c)
}

/// `srcset` for a thumbnail link (`/api/media/{id}/thumb...`): the same
/// picture at three widths, so small grid cells and phones fetch less.
/// None for any other link.
pub fn thumb_srcset(url: &str) -> Option<String> {
    if !url.contains("/api/media/") || !url.contains("/thumb") || url.contains("w=") {
        return None;
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    Some([320, 520, 720].iter().map(|w| format!("{url}{sep}w={w} {w}w")).collect::<Vec<_>>().join(", "))
}

/// The `sizes` that goes with [`thumb_srcset`] in grids and rows.
pub const THUMB_SIZES: &str = "(max-width: 640px) 50vw, (max-width: 1100px) 33vw, 300px";

#[cfg(test)]
mod card_tests {
    #[test]
    fn colours_and_srcsets() {
        assert_eq!(super::safe_hex_color("#a1B2c3"), Some("#a1B2c3"));
        assert_eq!(super::safe_hex_color("red;x:1"), None);
        let s = super::thumb_srcset("/api/media/5/thumb?access=ab").unwrap();
        assert!(s.starts_with("/api/media/5/thumb?access=ab&w=320 320w"));
        assert!(super::thumb_srcset("/api/media/5/preview").is_none());
    }
}
