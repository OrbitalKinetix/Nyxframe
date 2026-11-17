//! Clips: a start and end inside a video, shared as a link that plays (and
//! loops) just that part, or downloaded as its own file.
//!
//! Times in links may be plain seconds ("90"), clock style ("1:30") or
//! YouTube style ("1m30s").

/// Longest clip that can be downloaded.
pub const MAX_CLIP_SECONDS: f64 = 90.0;
/// Shortest clip.
pub const MIN_CLIP_SECONDS: f64 = 1.0;
/// Length of a clip started from "now" without an end.
pub const DEFAULT_CLIP_SECONDS: f64 = 15.0;

/// Seconds in "90", "90.5", "1:30", "1:02:03", "1m30s", "2h", "45s".
pub fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(v) = s.parse::<f64>() {
        return (v.is_finite() && v >= 0.0).then_some(v);
    }
    if s.contains(':') {
        return crate::chapters::stamp_seconds(s);
    }
    // 1h2m3s
    let mut total = 0.0;
    let mut num = String::new();
    let mut any = false;
    for ch in s.chars() {
        match ch {
            '0'..='9' | '.' => num.push(ch),
            'h' | 'm' | 's' => {
                let v: f64 = num.parse().ok()?;
                num.clear();
                total += v * match ch {
                    'h' => 3600.0,
                    'm' => 60.0,
                    _ => 1.0,
                };
                any = true;
            }
            _ => return None,
        }
    }
    if !num.is_empty() {
        return None;
    }
    any.then_some(total)
}

/// "1:05" style for a link (whole seconds; "1:02:03" past an hour).
pub fn link_time(seconds: f64) -> String {
    let s = seconds.max(0.0).floor() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub start: f64,
    pub end: f64,
}

impl Range {
    pub fn len(&self) -> f64 {
        self.end - self.start
    }
}

/// A clip range from link/form values: start required, end optional (a
/// start alone is just "play from here" and gives `None`). The end is kept
/// inside the video and the clip at most [`MAX_CLIP_SECONDS`] long.
pub fn range(start: Option<&str>, end: Option<&str>, duration: Option<f64>) -> Option<Range> {
    let start = parse_time(start?)?;
    let end = parse_time(end?)?;
    fit(start, end, duration)
}

/// Fits numbers into a valid clip.
pub fn fit(start: f64, end: f64, duration: Option<f64>) -> Option<Range> {
    if !(start.is_finite() && end.is_finite()) || start < 0.0 {
        return None;
    }
    let dur = duration.filter(|d| d.is_finite() && *d > 0.0);
    if dur.is_some_and(|d| start >= d) {
        return None;
    }
    let mut end = end.min(start + MAX_CLIP_SECONDS);
    if let Some(d) = dur {
        end = end.min(d);
    }
    (end - start >= MIN_CLIP_SECONDS).then_some(Range { start, end })
}

/// The clip made by "Clip from here": the next [`DEFAULT_CLIP_SECONDS`].
pub fn from_position(position: f64, duration: Option<f64>) -> Option<Range> {
    let end = position + DEFAULT_CLIP_SECONDS;
    fit(position, end, duration).or_else(|| {
        // Near the end: take the last few seconds instead.
        let d = duration?;
        fit((d - DEFAULT_CLIP_SECONDS).max(0.0), d, Some(d))
    })
}

/// The query part of a clip link: `t=1:05&end=1:20`.
pub fn query(r: &Range) -> String {
    format!("t={}&end={}", link_time(r.start), link_time(r.end.ceil()))
}

/// File name for a downloaded clip.
pub fn file_name(title: &str, r: &Range) -> String {
    let base: String = title.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { ' ' }).collect();
    let base = base.split_whitespace().collect::<Vec<_>>().join(" ");
    let base: String = base.chars().take(60).collect();
    let base = if base.is_empty() { "clip".to_string() } else { base };
    format!("{base} ({}-{}).mp4", link_time(r.start).replace(':', "."), link_time(r.end.ceil()).replace(':', "."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_time_styles() {
        assert_eq!(parse_time("90"), Some(90.0));
        assert_eq!(parse_time("1:30"), Some(90.0));
        assert_eq!(parse_time("1:02:03"), Some(3723.0));
        assert_eq!(parse_time("1m30s"), Some(90.0));
        assert_eq!(parse_time("2h"), Some(7200.0));
        assert_eq!(parse_time("12.5"), Some(12.5));
        assert_eq!(parse_time("1m30"), None);
        assert_eq!(parse_time("-4"), None);
        assert_eq!(parse_time("abc"), None);
        assert_eq!(parse_time(""), None);
    }

    #[test]
    fn ranges_are_bounded() {
        assert_eq!(range(Some("10"), Some("20"), Some(100.0)), Some(Range { start: 10.0, end: 20.0 }));
        assert_eq!(range(Some("10"), Some("500"), Some(100.0)), Some(Range { start: 10.0, end: 100.0 }));
        assert_eq!(range(Some("0"), Some("500"), None), Some(Range { start: 0.0, end: MAX_CLIP_SECONDS }));
        assert_eq!(range(Some("20"), Some("10"), None), None);
        assert_eq!(range(Some("20"), Some("20.5"), None), None);
        assert_eq!(range(Some("200"), Some("210"), Some(100.0)), None);
        assert_eq!(range(Some("10"), None, None), None);
    }

    #[test]
    fn from_position_near_the_end() {
        assert_eq!(from_position(10.0, Some(100.0)), Some(Range { start: 10.0, end: 25.0 }));
        assert_eq!(from_position(99.5, Some(100.0)), Some(Range { start: 85.0, end: 100.0 }));
    }

    #[test]
    fn links_and_names() {
        let r = Range { start: 65.2, end: 80.4 };
        assert_eq!(query(&r), "t=1:05&end=1:21");
        assert_eq!(file_name("My / Video: Part 2", &r), "My Video Part 2 (1.05-1.21).mp4");
        assert_eq!(link_time(3725.0), "1:02:05");
    }
}
