//! Chapters from a video's description, the way YouTube reads them: lines
//! that start (or end) with a timestamp, the first at 0:00, in order.
//!
//! ```text
//! 0:00 Intro
//! 1:24 - The build
//! (12:05) Results
//! Outro 1:02:10
//! ```

#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub start: f64,
    pub title: String,
}

/// Seconds in a timestamp: "1:02:03", "12:05", "0:00", optionally in
/// brackets ("1:02:03.5" is cut to whole seconds).
pub fn stamp_seconds(s: &str) -> Option<f64> {
    parse_stamp(s)
}

fn parse_stamp(s: &str) -> Option<f64> {
    let s = s.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']'));
    let s = s.split('.').next()?;
    let parts: Vec<&str> = s.split(':').collect();
    if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.is_empty() || p.len() > 2 || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let n: Vec<u64> = parts.iter().map(|p| p.parse().unwrap_or(0)).collect();
    let (h, m, sec) = if n.len() == 3 { (n[0], n[1], n[2]) } else { (0, n[0], n[1]) };
    if sec >= 60 || (n.len() == 3 && m >= 60) {
        return None;
    }
    Some((h * 3600 + m * 60 + sec) as f64)
}

const SEPARATORS: &[char] = &['-', '–', '—', ':', '|', '·', '•', '>', ' ', '\t'];

fn clean_title(s: &str) -> String {
    let t = s.trim_matches(|c: char| SEPARATORS.contains(&c) || c.is_whitespace());
    let mut out = String::new();
    for w in t.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    if out.chars().count() > 100 {
        out = out.chars().take(100).collect();
    }
    out
}

fn line_chapter(line: &str) -> Option<Chapter> {
    let line = line.trim().trim_start_matches(|c: char| matches!(c, '-' | '•' | '*' | '·' | '▶' | '►')).trim();
    let first = line.split_whitespace().next()?;
    if let Some(t) = parse_stamp(first) {
        let title = clean_title(&line[line.find(first)? + first.len()..]);
        return (!title.is_empty()).then_some(Chapter { start: t, title });
    }
    let last = line.split_whitespace().last()?;
    if let Some(t) = parse_stamp(last) {
        let title = clean_title(&line[..line.rfind(last)?]);
        return (!title.is_empty()).then_some(Chapter { start: t, title });
    }
    None
}

/// Chapters in `text`, or none when it doesn't list at least two starting
/// at 0:00 in increasing order. Later lines that go backwards are skipped.
pub fn parse(text: &str) -> Vec<Chapter> {
    let mut out: Vec<Chapter> = Vec::new();
    for line in text.lines() {
        let Some(c) = line_chapter(line) else { continue };
        if out.is_empty() {
            if c.start != 0.0 {
                continue;
            }
        } else if c.start <= out.last().map_or(-1.0, |l| l.start) {
            continue;
        }
        out.push(c);
        if out.len() >= 200 {
            break;
        }
    }
    if out.len() < 2 { Vec::new() } else { out }
}

/// Drops chapters that start past the end (a description for a longer
/// cut of the video), keeping at least two or none.
pub fn fit(mut chapters: Vec<Chapter>, duration: f64) -> Vec<Chapter> {
    if duration > 0.0 {
        chapters.retain(|c| c.start < duration - 1.0);
    }
    if chapters.len() < 2 { Vec::new() } else { chapters }
}

/// Index of the chapter playing at `time`.
pub fn at(chapters: &[Chapter], time: f64) -> Option<usize> {
    if chapters.is_empty() || !time.is_finite() {
        return None;
    }
    Some(chapters.partition_point(|c| c.start <= time).saturating_sub(1))
}

/// Where "next chapter" goes from `time`, if there is a later one.
pub fn next_start(chapters: &[Chapter], time: f64) -> Option<f64> {
    chapters.iter().map(|c| c.start).find(|s| *s > time + 0.5)
}

/// Where "previous chapter" goes: the start of this chapter, or of the one
/// before when this one started under 3 seconds ago.
pub fn previous_start(chapters: &[Chapter], time: f64) -> Option<f64> {
    let i = at(chapters, time)?;
    let here = chapters[i].start;
    if time - here > 3.0 || i == 0 { Some(here) } else { Some(chapters[i - 1].start) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_youtube_style_chapters() {
        let d = "Thanks for watching!\n\n0:00 Intro\n1:24 - The build\n(12:05) Results\nOutro 1:02:10\nhttps://example.com 3:00 is not a chapter line? 9:99";
        let c = parse(d);
        assert_eq!(c.len(), 4);
        assert_eq!(c[0], Chapter { start: 0.0, title: "Intro".into() });
        assert_eq!(c[1].start, 84.0);
        assert_eq!(c[1].title, "The build");
        assert_eq!(c[2].start, 725.0);
        assert_eq!(c[3], Chapter { start: 3730.0, title: "Outro".into() });
    }

    #[test]
    fn needs_a_start_at_zero_and_two_entries() {
        assert!(parse("1:00 Late start\n2:00 More").is_empty());
        assert!(parse("0:00 Only one").is_empty());
        assert!(parse("no stamps here").is_empty());
        let c = parse("00:00 A\n0:30 B\n0:10 backwards\n1:00 C");
        assert_eq!(c.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["A", "B", "C"]);
    }

    #[test]
    fn lookups() {
        let c = parse("0:00 A\n1:00 B\n2:00 C");
        assert_eq!(at(&c, 0.0), Some(0));
        assert_eq!(at(&c, 59.9), Some(0));
        assert_eq!(at(&c, 60.0), Some(1));
        assert_eq!(at(&c, 500.0), Some(2));
        assert_eq!(next_start(&c, 10.0), Some(60.0));
        assert_eq!(next_start(&c, 130.0), None);
        assert_eq!(previous_start(&c, 70.0), Some(60.0));
        assert_eq!(previous_start(&c, 61.0), Some(0.0));
        assert_eq!(fit(c.clone(), 90.0).len(), 2);
        assert!(fit(c, 30.0).is_empty());
    }
}
