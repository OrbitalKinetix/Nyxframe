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
        "gallery_font" => &["system", "serif", "mono", "rounded", "readable"],
        "card_info_display" => &["overlay", "below", "hidden", "minimal"],
        "column_gap" => &["tight", "normal", "wide", "none"],
        // Website look, part 2 (2026-12-18, plan section 6).
        "theme_schedule" => &["off", "night"],
        "surface_material" => &["standard", "glass", "solid", "oled"],
        "text_size" => &["90", "100", "110", "120", "130"],
        "line_spacing" => &["normal", "relaxed", "airy"],
        "reading_width" => &["narrow", "normal", "wide"],
        "focus_ring" => &["normal", "strong"],
        "ambient_layer" => &["none", "snow", "stars", "fireflies"],
        "vision_palette" => &["normal", "protan", "deutan", "tritan"],
        "card_radius" => &["sharp", "soft", "round"],
        "card_title_lines" => &["1", "2", "3"],
        "player_skin" => &["classic", "minimal", "floating"],
        "player_bar_size" => &["thin", "normal", "thick"],
        "logo_style" => &["classic", "outline", "glow", "pulse"],
        "start_page" => &["home", "following", "library", "browse"],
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
    // Section 6: each one an attribute the stylesheet keys on, or a variable.
    for (name, key) in [
        ("data-material", "surface_material"),
        ("data-text", "text_size"),
        ("data-lines", "line_spacing"),
        ("data-read", "reading_width"),
        ("data-focus", "focus_ring"),
        ("data-ambient", "ambient_layer"),
        ("data-vision", "vision_palette"),
        ("data-radius", "card_radius"),
        ("data-tlines", "card_title_lines"),
        ("data-pskin", "player_skin"),
        ("data-pbar", "player_bar_size"),
        ("data-logo", "logo_style"),
    ] {
        if let Some(v) = choice(get, key) {
            l.attrs.push((name, v));
        }
    }
    if flag(get, "calm_mode") {
        l.attrs.push(("data-calm", "1".into()));
    }
    if let Some(c) = get("player_bar_color").and_then(|v| hex(&v)) {
        l.vars.push(("--pbar", c));
    }
    // Theme studio: own colours, used only when the text stays readable.
    if let Some((kind, t)) = studio(get) {
        l.attrs.push(("data-studio", kind.into()));
        l.vars.extend(t);
    }
    if let Some(id) = get("wallpaper_media_id").and_then(|v| v.parse::<i64>().ok()).filter(|n| *n > 0) {
        l.attrs.push(("data-wall", "1".into()));
        l.vars.push(("--wall", format!("url(/api/media/{id}/thumb.webp?w=1440)")));
        let dim = get("wallpaper_dim").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.55).clamp(0.2, 0.9);
        l.vars.push(("--wall-dim", format!("{dim:.2}")));
    }
    l
}

/// Relative luminance of a `#rrggbb` (WCAG 2).
pub fn luminance(hex_: &str) -> Option<f64> {
    let h = hex(hex_)?;
    let ch = |i: usize| {
        let c = u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0) as f64 / 255.0;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    Some(0.2126 * ch(1) + 0.7152 * ch(3) + 0.0722 * ch(5))
}

/// WCAG contrast ratio of two colours (1 to 21).
pub fn contrast(a: &str, b: &str) -> Option<f64> {
    let (x, y) = (luminance(a)?, luminance(b)?);
    let (hi, lo) = if x > y { (x, y) } else { (y, x) };
    Some((hi + 0.05) / (lo + 0.05))
}

/// A video's dominant colour turned into a usable accent: mixed towards
/// white or black until its luminance sits between 0.2 and 0.6, so buttons
/// and links stay readable on both the dark and the light theme.
pub fn video_accent(hex_: &str) -> Option<String> {
    let h = hex(hex_)?;
    let rgb: Vec<f64> = (0..3).map(|i| u8::from_str_radix(&h[1 + i * 2..3 + i * 2], 16).unwrap_or(0) as f64).collect();
    let at = |t: f64, to: f64| -> String {
        let c: Vec<u8> = rgb.iter().map(|v| (v + (to - v) * t).round().clamp(0.0, 255.0) as u8).collect();
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    };
    let l = luminance(&h)?;
    let to = if l < 0.2 { 255.0 } else if l > 0.6 { 0.0 } else { return Some(h) };
    (1..=20).map(|i| at(i as f64 / 20.0, to)).find(|c| luminance(c).is_some_and(|l| (0.2..=0.6).contains(&l)))
}

/// Text on background and on panels must reach 4.5:1 (WCAG AA).
pub const MIN_CONTRAST: f64 = 4.5;

/// The theme studio's colours as variables (`--s-*`, mapped onto the theme
/// tokens by the stylesheet so they also beat the light-theme rules), plus
/// whether the result is a light or a dark surface; None when unset or unreadable.
fn studio(get: &dyn Fn(&str) -> Option<String>) -> Option<(&'static str, Vec<(&'static str, String)>)> {
    let bg = get("theme_bg").and_then(|v| hex(&v))?;
    let text = get("theme_text").and_then(|v| hex(&v))?;
    let panel = get("theme_panel").and_then(|v| hex(&v)).unwrap_or_else(|| bg.clone());
    if contrast(&text, &bg)? < MIN_CONTRAST || contrast(&text, &panel)? < MIN_CONTRAST {
        return None;
    }
    let rgb = |h: &str| (0..3).map(|i| u8::from_str_radix(&h[1 + i * 2..3 + i * 2], 16).unwrap_or(0).to_string()).collect::<Vec<_>>().join(",");
    let kind = if luminance(&bg)? > 0.4 { "light" } else { "dark" };
    Some((
        kind,
        vec![
            ("--s-bg", bg.clone()),
            ("--s-bg-rgb", rgb(&bg)),
            ("--s-panel-rgb", rgb(&panel)),
            ("--s-fg-rgb", rgb(&text)),
            ("--s-bg2", format!("color-mix(in srgb, {bg} 88%, {text})")),
            ("--s-panel", panel),
            ("--s-text", text.clone()),
            ("--s-text2", format!("color-mix(in srgb, {text} 85%, {bg})")),
            ("--s-muted", format!("color-mix(in srgb, {text} 62%, {bg})")),
            ("--s-dim", format!("color-mix(in srgb, {text} 48%, {bg})")),
            ("--s-line", format!("color-mix(in srgb, {text} 16%, {bg})")),
            ("--s-line2", format!("color-mix(in srgb, {text} 28%, {bg})")),
        ],
    ))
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
    #[test]
    fn video_accent_is_readable() {
        for c in ["#000000", "#ffffff", "#0a0a30", "#ff0000", "#7a5cff"] {
            let a = super::video_accent(c).unwrap();
            let l = super::luminance(&a).unwrap();
            assert!((0.2..=0.6).contains(&l), "{c} -> {a} ({l})");
        }
        assert_eq!(super::video_accent("#888888").as_deref(), Some("#888888"));
        assert!(super::video_accent("red").is_none());
    }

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
    fn studio_needs_readable_text() {
        let ok = site(&from(&[("theme_bg", "#101820"), ("theme_text", "#f2f2f2"), ("theme_panel", "#1a2430")]));
        assert!(ok.attrs.contains(&("data-studio", "dark".into())));
        assert!(ok.declarations().contains("--s-bg:#101820"));
        assert!(ok.declarations().contains("--s-bg-rgb:16,24,32"));
        let light = site(&from(&[("theme_bg", "#fdf6e3"), ("theme_text", "#2b2b2b")]));
        assert!(light.attrs.contains(&("data-studio", "light".into())));
        let bad = site(&from(&[("theme_bg", "#777777"), ("theme_text", "#888888")]));
        assert!(!bad.attrs.iter().any(|(k, _)| *k == "data-studio"));
        assert!((contrast("#000000", "#ffffff").unwrap() - 21.0).abs() < 0.01);
    }

    #[test]
    fn section_six_options() {
        let l = site(&from(&[("ambient_layer", "snow"), ("text_size", "120"), ("text_size_bad", "x"), ("calm_mode", "true"), ("wallpaper_media_id", "42"), ("wallpaper_dim", "5"), ("logo_style", "neon")]));
        assert!(l.attrs.contains(&("data-ambient", "snow".into())));
        assert!(l.attrs.contains(&("data-text", "120".into())));
        assert!(l.attrs.contains(&("data-calm", "1".into())));
        assert!(!l.attrs.iter().any(|(k, _)| *k == "data-logo"));
        assert!(l.declarations().contains("--wall:url(/api/media/42/thumb.webp?w=1440)"));
        assert!(l.declarations().contains("--wall-dim:0.90"));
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
