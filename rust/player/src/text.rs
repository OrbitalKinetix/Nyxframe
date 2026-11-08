//! A description split into plain text, links and timestamps, so every
//! client shows the same clickable "1:24" and links (the website renders
//! them as HTML, the apps as tappable text).

#[derive(Debug, Clone, PartialEq)]
pub enum Piece<'a> {
    Text(&'a str),
    /// A web link (`url`) followed by trailing punctuation that isn't part of it.
    Link { url: &'a str, rest: &'a str },
    /// A timestamp: `word` as written, `seconds` where it points.
    Stamp { seconds: f64, word: &'a str },
}

/// Splits `text` keeping every character (joining the pieces gives the
/// text back).
pub fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut out: Vec<Piece> = Vec::new();
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end_matches(char::is_whitespace);
        let tail = &piece[word.len()..];
        if (word.starts_with("https://") || word.starts_with("http://")) && word.len() > 10 {
            let end = word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\'']).len();
            out.push(Piece::Link { url: &word[..end], rest: &word[end..] });
            if !tail.is_empty() {
                out.push(Piece::Text(tail));
            }
            continue;
        }
        let core = word.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | '.' | ';'));
        match crate::chapters::stamp_seconds(core).filter(|_| core.contains(':')) {
            Some(seconds) => {
                out.push(Piece::Stamp { seconds, word });
                if !tail.is_empty() {
                    out.push(Piece::Text(tail));
                }
            }
            None => out.push(Piece::Text(piece)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_links_and_stamps() {
        let p = pieces("See https://example.com/x. At (1:24) it starts");
        assert_eq!(p[0], Piece::Text("See "));
        assert_eq!(p[1], Piece::Link { url: "https://example.com/x", rest: "." });
        assert_eq!(p[2], Piece::Text(" "));
        assert_eq!(p[3], Piece::Text("At "));
        assert_eq!(p[4], Piece::Stamp { seconds: 84.0, word: "(1:24)" });
        let joined: String = p
            .iter()
            .map(|x| match x {
                Piece::Text(t) => t.to_string(),
                Piece::Link { url, rest } => format!("{url}{rest}"),
                Piece::Stamp { word, .. } => word.to_string(),
            })
            .collect();
        assert_eq!(joined, "See https://example.com/x. At (1:24) it starts");
    }

    #[test]
    fn plain_numbers_are_not_stamps() {
        assert!(pieces("in 2024 we 10 people").iter().all(|p| matches!(p, Piece::Text(_))));
    }
}
