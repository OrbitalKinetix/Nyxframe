//! Crowd moments: the times people point at in comments ("2:41 the jump
//! scare 😂"), gathered into markers on the seek bar.
//!
//! Every comment — the site's own and the ones imported from YouTube — is
//! scanned for timestamps. Mentions a few seconds apart are one moment. A
//! comment that lists lots of times is a track list or a summary, not a
//! reaction, so it is left out.

use crate::text::{Piece, pieces};

/// Mentions this close together are the same moment.
pub const MERGE_SECONDS: f64 = 4.0;
/// Most moments returned.
pub const MAX_MOMENTS: usize = 40;
/// Comments with more timestamps than this are lists, not reactions.
pub const MAX_STAMPS_PER_COMMENT: usize = 3;
/// Quotes kept per moment.
pub const MAX_SAMPLES: usize = 3;
const SNIPPET_CHARS: usize = 90;

/// One comment, as the extractor needs it.
#[derive(Debug, Clone)]
pub struct Comment {
    pub text: String,
    pub author: String,
    /// Likes on the comment (orders the quotes).
    pub likes: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub text: String,
    pub author: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    /// Where the marker goes (the earliest mention in the group).
    pub start: f64,
    /// How many comments point here.
    pub count: usize,
    /// A few of those comments, most liked first.
    pub samples: Vec<Sample>,
}

/// The comment's words around its timestamps, trimmed for a tooltip.
fn snippet(text: &str) -> String {
    let mut out = String::new();
    for p in pieces(text) {
        match p {
            Piece::Text(t) => out.push_str(t),
            Piece::Link { .. } => out.push('…'),
            Piece::Stamp { .. } => out.push(' '),
        }
    }
    let words: Vec<&str> = out.split_whitespace().collect();
    let joined = words.join(" ");
    let trimmed = joined.trim_matches(|c: char| matches!(c, '-' | '–' | '—' | ':' | '|' | ',' | '.') || c.is_whitespace());
    if trimmed.chars().count() > SNIPPET_CHARS {
        let cut: String = trimmed.chars().take(SNIPPET_CHARS - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        trimmed.to_string()
    }
}

/// Moments from `comments`, in time order. `duration` (if known) drops
/// times past the end.
pub fn extract(comments: &[Comment], duration: Option<f64>) -> Vec<Moment> {
    struct Mention<'a> {
        at: f64,
        c: &'a Comment,
        text: String,
    }
    let mut mentions: Vec<Mention> = Vec::new();
    for c in comments {
        let mut stamps: Vec<f64> = pieces(&c.text).into_iter().filter_map(|p| if let Piece::Stamp { seconds, .. } = p { Some(seconds) } else { None }).collect();
        stamps.dedup();
        if stamps.is_empty() || stamps.len() > MAX_STAMPS_PER_COMMENT {
            continue;
        }
        let text = snippet(&c.text);
        for at in stamps {
            if duration.is_some_and(|d| d.is_finite() && d > 0.0 && at >= d) {
                continue;
            }
            mentions.push(Mention { at, c, text: text.clone() });
        }
    }
    mentions.sort_by(|a, b| a.at.partial_cmp(&b.at).unwrap_or(std::cmp::Ordering::Equal));
    let mut groups: Vec<Vec<Mention>> = Vec::new();
    for m in mentions {
        match groups.last_mut() {
            Some(g) if m.at - g[0].at <= MERGE_SECONDS => g.push(m),
            _ => groups.push(vec![m]),
        }
    }
    let mut out: Vec<Moment> = groups
        .into_iter()
        .map(|mut g| {
            let start = g[0].at;
            // One comment pointing twice at the same moment counts once.
            let mut seen: Vec<*const Comment> = Vec::new();
            g.retain(|m| {
                let p = m.c as *const Comment;
                if seen.contains(&p) {
                    false
                } else {
                    seen.push(p);
                    true
                }
            });
            g.sort_by(|a, b| b.c.likes.cmp(&a.c.likes).then(b.text.len().cmp(&a.text.len())));
            let samples = g.iter().filter(|m| !m.text.is_empty()).take(MAX_SAMPLES).map(|m| Sample { text: m.text.clone(), author: m.c.author.clone() }).collect();
            Moment { start, count: g.len(), samples }
        })
        .collect();
    if out.len() > MAX_MOMENTS {
        // Keep the most talked-about ones, then put them back in order.
        out.sort_by(|a, b| b.count.cmp(&a.count).then(a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal)));
        out.truncate(MAX_MOMENTS);
        out.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(text: &str, likes: i64) -> Comment {
        Comment { text: text.into(), author: "a".into(), likes }
    }

    #[test]
    fn groups_nearby_mentions() {
        let m = extract(&[c("2:41 the jump scare 😂", 5), c("lol at 2:43", 9), c("10:00 ending", 1), c("no time here", 50)], None);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].start, 161.0);
        assert_eq!(m[0].count, 2);
        assert_eq!(m[0].samples[0].text, "lol at");
        assert_eq!(m[0].samples[1].text, "the jump scare 😂");
        assert_eq!(m[1].start, 600.0);
    }

    #[test]
    fn lists_and_out_of_range_times_are_skipped() {
        let list = c("0:00 intro 1:00 a 2:00 b 3:00 c", 100);
        let m = extract(&[list, c("5:00 wow", 1), c("1:00:00 nope", 1)], Some(400.0));
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].start, 300.0);
    }

    #[test]
    fn one_comment_counts_once_per_moment() {
        let m = extract(&[c("1:00 and again 1:02", 1)], None);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].count, 1);
    }

    #[test]
    fn caps_to_the_busiest() {
        let mut cs = Vec::new();
        for i in 0..60 {
            cs.push(c(&format!("{}:00 x", i % 60), 0));
        }
        cs.push(c("7:00 y", 0));
        let m = extract(&cs, None);
        assert_eq!(m.len(), MAX_MOMENTS);
        assert!(m.windows(2).all(|w| w[0].start < w[1].start));
        assert!(m.iter().any(|x| x.start == 420.0 && x.count == 2));
    }

    #[test]
    fn snippets_are_short() {
        let long = format!("1:00 {}", "word ".repeat(40));
        let m = extract(&[c(&long, 0)], None);
        assert!(m[0].samples[0].text.chars().count() <= SNIPPET_CHARS);
        assert!(m[0].samples[0].text.ends_with('…'));
    }
}
