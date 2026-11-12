//! Appearance: which look choices exist, and how a person's saved settings
//! become page attributes (`data-*` on `<html>` / the channel) and CSS custom
//! properties. The server renders them into every page (no flash, no script
//! needed); the website's Appearance editor runs the same code as
//! WebAssembly for its live preview, so what you see is what gets saved.
//!
//! Settings are read through a lookup closure (`key -> Option<String>`;
//! booleans as "true"/"false", numbers as text) so this crate stays free of
//! JSON dependencies.

/// The allowed values for every choice-type appearance setting, first one
/// listed is not necessarily the default (see the server's defaults).
pub fn choices(key: &str) -> Option<&'static [&'static str]> {
    Some(match key {
        "theme_mode" => &["system", "dark", "light"],
        "grid_density" => &["compact", "comfortable", "wide"],
        "grid_layout" => &["grid", "masonry"],
        "default_sort" => &["new", "popular", "downloads", "views", "old"],
        "profile_layout" => &["spotlight", "magazine", "stack", "split", "mosaic", "timeline"],
        "profile_banner_style" => &["gradient", "mesh", "frame", "aurora", "spotlight", "poster"],
        "profile_card_style" => &["glass", "solid", "outline", "elevated", "soft", "edge"],
        "profile_stat_style" => &["tiles", "ribbon", "minimal"],
        "profile_content_focus" => &["balanced", "gallery", "collections", "social"],
        "profile_hero_alignment" => &["split", "start", "center"],
        "profile_avatar_shape" => &["circle", "rounded", "square"],
        "profile_media_shape" => &["soft", "crisp", "poster"],
        "profile_surface_style" => &["standard", "quiet", "contrast", "editorial"],
        "profile_social_layout" => &["rail", "cards", "compact"],
        "profile_featured_panel" => &["uploads", "collections", "friends"],
        "profile_name_style" => &["display", "gradient", "glow", "outline"],
        "profile_header_style" => &["solid", "glass", "blur", "transparent", "gradient"],
        "card_hover_effect" => &["lift", "zoom", "reveal", "glow", "none"],
        "card_aspect_ratio" => &["16:9", "4:3", "1:1", "3:4", "free"],
        "media_border_style" => &["none", "soft", "crisp", "glow", "neon"],
        "gallery_font" => &["system", "serif", "mono", "rounded"],
        "card_info_display" => &["overlay", "below", "hidden", "minimal"],
        "column_gap" => &["tight", "normal", "wide", "none"],
        _ => return None,
    })
}

/// A `#rrggbb` color, lowercased; anything else is None.
pub fn hex(v: &str) -> Option<String> {
    let v = v.trim();
    (v.len() == 7 && v.starts_with('#') && v[1..].chars().all(|c| c.is_ascii_hexdigit())).then(|| v.to_ascii_lowercase())
}

/// Attributes and CSS variables for one element.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Look {
    pub attrs: Vec<(&'static str, String)>,
    pub vars: Vec<(&'static str, String)>,
}

impl Look {
    /// `--a:1;--b:2` (for a `style` attribute or a rule body). Values are
    /// produced here from validated input only (hex, numbers, escaped URL).
    pub fn declarations(&self) -> String {
        self.vars.iter().map(|(k, v)| format!("{k}:{v}")).collect::<Vec<_>>().join(";")
    }

    /// One line per entry: `data-x=value` for attributes, `--x=value` for
    /// variables. The website's preview applies these as they come.
    pub fn encode(&self) -> String {
        let mut out = String::new();
        for (k, v) in self.attrs.iter().chain(self.vars.iter()) {
            out.push_str(k);
            out.push('=');
            out.push_str(v);
            out.push('\n');
        }
        out
    }
}

fn choice(get: &dyn Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    let v = get(key)?;
    choices(key)?.contains(&v.as_str()).then_some(v)
}

fn flag(get: &dyn Fn(&str) -> Option<String>, key: &str) -> bool {
    matches!(get(key).as_deref(), Some("true" | "1" | "on"))
}

fn number(get: &dyn Fn(&str) -> Option<String>, key: &str, lo: f64, hi: f64) -> Option<f64> {
    get(key)?.trim().parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| n.clamp(lo, hi))
}

fn trim_num(n: f64) -> String {
    let s = format!("{n:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A URL safe inside `url("...")`: https/http only, with every character
/// that could end the string or the declaration percent-encoded.
pub fn css_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if !(raw.starts_with("https://") || raw.starts_with("http://")) || raw.len() > 500 {
        return None;
    }
    let mut out = String::with_capacity(raw.len() + 8);
    for c in raw.chars() {
        match c {
            '"' | '\'' | '(' | ')' | '\\' | '<' | '>' | ';' | '{' | '}' => out.push_str(&format!("%{:02X}", c as u32)),
            c if c.is_whitespace() || c.is_control() => {}
            c => out.push(c),
        }
    }
    Some(format!("url(\"{out}\")"))
}

/// The site-wide look for the person viewing (goes on `<html>`).
pub fn site(get: &dyn Fn(&str) -> Option<String>) -> Look {
    let mut l = Look::default();
    let attr = |l: &mut Look, name: &'static str, key: &str| {
        if let Some(v) = choice(get, key) {
            l.attrs.push((name, v.replace(':', "-")));
        }
    };
    attr(&mut l, "data-theme", "theme_mode");
    attr(&mut l, "data-density", "grid_density");
    attr(&mut l, "data-layout", "grid_layout");
    attr(&mut l, "data-gap", "column_gap");
    attr(&mut l, "data-ratio", "card_aspect_ratio");
    attr(&mut l, "data-hover", "card_hover_effect");
    attr(&mut l, "data-info", "card_info_display");
    attr(&mut l, "data-border", "media_border_style");
    attr(&mut l, "data-font", "gallery_font");
    if flag(get, "reduce_motion") {
        l.attrs.push(("data-motion", "reduce".into()));
    }
    if flag(get, "blur_video_previews") {
        l.attrs.push(("data-blur-video", "1".into()));
    }
    if let Some(a) = get("accent_color").and_then(|v| hex(&v)) {
        l.vars.push(("--accent", a));
    }
    if let Some(a) = get("accent_secondary").and_then(|v| hex(&v)) {
        l.vars.push(("--accent2", a));
    }
    if let Some(t) = get("gallery_bg_color").and_then(|v| hex(&v)) {
        l.attrs.push(("data-tint", "1".into()));
        l.vars.push(("--tint", t));
    }
    l
}

/// A channel page's look, from the channel owner's settings (goes on the
/// channel's wrapper element, so it never leaks into the rest of the site).
pub fn channel(get: &dyn Fn(&str) -> Option<String>) -> Look {
    let mut l = Look::default();
    for (name, key) in [
        ("data-playout", "profile_layout"),
        ("data-banner", "profile_banner_style"),
        ("data-card", "profile_card_style"),
        ("data-stats", "profile_stat_style"),
        ("data-focus", "profile_content_focus"),
        ("data-align", "profile_hero_alignment"),
        ("data-avatar", "profile_avatar_shape"),
        ("data-media", "profile_media_shape"),
        ("data-surface", "profile_surface_style"),
        ("data-social", "profile_social_layout"),
        ("data-featured", "profile_featured_panel"),
        ("data-name", "profile_name_style"),
        ("data-header", "profile_header_style"),
    ] {
        if let Some(v) = choice(get, key) {
            l.attrs.push((name, v));
        }
    }
    let color = get("profile_bg_color").and_then(|v| hex(&v)).or_else(|| get("profile_color").and_then(|v| hex(&v)));
    if let Some(c) = color {
        l.vars.push(("--ch", c));
    }
    if let Some(u) = get("profile_backdrop_image_url").and_then(|v| css_url(&v)) {
        l.attrs.push(("data-backdrop", "1".into()));
        l.vars.push(("--ch-img", u));
        l.vars.push(("--ch-img-a", trim_num(number(get, "profile_backdrop_strength", 0.0, 0.55).unwrap_or(0.18))));
    }
    if let Some(o) = number(get, "profile_surface_opacity", 0.2, 1.0) {
        l.vars.push(("--ch-surf-a", trim_num(o)));
    }
    if let Some(b) = number(get, "profile_surface_blur", 0.0, 24.0) {
        l.vars.push(("--ch-blur", format!("{}px", trim_num(b))));
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| pairs.iter().find(|(a, _)| *a == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn site_look_maps_and_validates() {
        let l = site(&from(&[("theme_mode", "light"), ("card_aspect_ratio", "16:9"), ("grid_density", "huge"), ("accent_color", "#ABCDEF"), ("reduce_motion", "true")]));
        assert!(l.attrs.contains(&("data-theme", "light".into())));
        assert!(l.attrs.contains(&("data-ratio", "16-9".into())));
        assert!(!l.attrs.iter().any(|(k, _)| *k == "data-density"));
        assert!(l.attrs.contains(&("data-motion", "reduce".into())));
        assert_eq!(l.declarations(), "--accent:#abcdef");
    }

    #[test]
    fn bad_colors_are_dropped() {
        let l = site(&from(&[("accent_color", "red;}body{display:none"), ("gallery_bg_color", "")]));
        assert!(l.vars.is_empty());
    }

    #[test]
    fn channel_url_is_escaped() {
        let l = channel(&from(&[("profile_backdrop_image_url", "https://x.test/a\");}*{x:url(y"), ("profile_backdrop_strength", "9")]));
        let img = &l.vars.iter().find(|(k, _)| *k == "--ch-img").unwrap().1;
        assert_eq!(img, "url(\"https://x.test/a%22%29%3B%7D*%7Bx:url%28y\")");
        assert!(l.vars.contains(&("--ch-img-a", "0.55".into())));
        assert!(channel(&from(&[("profile_backdrop_image_url", "javascript:alert(1)")])).vars.is_empty());
    }

    #[test]
    fn encode_lines() {
        let l = site(&from(&[("gallery_font", "serif"), ("gallery_bg_color", "#112233")]));
        assert_eq!(l.encode(), "data-font=serif\ndata-tint=1\n--tint=#112233\n");
    }
}
