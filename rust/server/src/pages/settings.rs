//! Settings: profile, account and security, privacy, notifications,
//! playback, integrations and developer tools. Each card is its own form;
//! the browser module sends it to the matching /api/me endpoint.

use super::{Head, api, boot, icon, layout, s, signed_in};
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::routes::{account as acc, notify as ntf, social as soc};
use crate::util::{json_list, tobool};
use maud::{Markup, html};
use serde_json::{Value, json};

fn check(name: &str, label: &str, on: bool) -> Markup {
    html! { label.check { input type="checkbox" name=(name) checked[on]; " " (label) } }
}

fn toggle(name: &str, label: &str, hint: &str, on: bool) -> Markup {
    html! { label.toggle { input type="checkbox" name=(name) checked[on]; span.sw {} span { b { (label) } small { (hint) } } } }
}

/// A row of pill-shaped radio choices. `opts` are (value, label, hint).
fn seg(name: &str, label: &str, cur: &str, opts: &[(&str, &str, &str)]) -> Markup {
    html! {
        fieldset.look-field {
            legend { (label) }
            div.seg role="radiogroup" {
                @for (v, l, h) in opts {
                    label.seg-opt title=[(!h.is_empty()).then_some(*h)] {
                        input type="radio" name=(name) value=(v) checked[cur == *v];
                        span { (l) }
                    }
                }
            }
        }
    }
}

/// A color that may be empty ("none"/"auto"): the × clears it.
fn color_opt(name: &str, label: &str, cur: &str, fallback: &str, empty_label: &str) -> Markup {
    let empty = nyxframe_forms::look::hex(cur).is_none();
    html! {
        div.field.look-color {
            label { (label) }
            div.color-row {
                input type="color" name=(name) value=(if empty { fallback } else { cur }) data-empty=[empty.then_some("1")];
                span.color-val { @if empty { (empty_label) } @else { (cur) } }
                button.iconbtn.sm type="button" data-clear-color=(name) aria-label=(format!("Clear {label}")) title=(empty_label) { (icon("x")) }
            }
        }
    }
}

fn range(name: &str, label: &str, min: f64, max: f64, step: f64, cur: f64, unit: &str) -> Markup {
    html! {
        div.field.look-range {
            label { (label) output data-for=(name) data-unit=(unit) { (fmt_num(cur)) (unit) } }
            input type="range" name=(name) min=(min) max=(max) step=(step) value=(fmt_num(cur));
        }
    }
}

fn fmt_num(n: f64) -> String {
    let s = format!("{n:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

const ACCENTS: &[&str] = &["#e8455f", "#ff8a5c", "#f5b84a", "#37c9a7", "#3fa7f5", "#7b6cff", "#c35cf0", "#ff5fa2"];

/// A picker of your own posts / series for the Channel page card.
fn pick(name: &str, label: &str, cur: i64, rows: &[Value], key: &str) -> Markup {
    html! {
        label.field { span { (label) } select name=(name) { option value="0" { "None" } @for r in rows { @let id = r.i("id").unwrap_or(0); option value=(id) selected[id == cur] { (r.s(key).filter(|t| !t.is_empty()).unwrap_or_else(|| format!("#{id}"))) } } } }
    }
}

fn card(id: &str, ico: &str, title: &str, sub: &str, body: Markup) -> Markup {
    html! {
        section.set-card #(id) {
            div.set-head { span.set-ico { (icon(ico)) } div { h2 { (title) } p { (sub) } } }
            (body)
        }
    }
}

pub async fn settings(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/settings")) };
    let u = &user;
    let prefs = &u["user_settings"];
    let pref = |k: &str, d: bool| prefs.get(k).map(|v| tobool(Some(v))).unwrap_or(d);
    let defaults = Value::Object(crate::user_settings::defaults());
    // Current value of a text/choice setting, falling back to the default.
    let cur = |k: &str| prefs.get(k).and_then(Value::as_str).or_else(|| defaults[k].as_str()).unwrap_or("").to_string();
    let curn = |k: &str| prefs.get(k).and_then(Value::as_f64).or_else(|| defaults[k].as_f64()).unwrap_or(0.0);
    let looks: Value = serde_json::from_str(acc::LOOKS).unwrap_or_else(|_| json!({ "gallery": [], "profile": [] }));
    let me_id = u.i("id").unwrap_or(0);
    let mut samples = crate::media::fetch_feed(&req, Some(me_id), move |q| Some(format!("m.user_id={}", q.bind(me_id))), super::RECENT, 4, 0).await.unwrap_or_default();
    if samples.len() < 4 {
        samples = crate::media::fetch_feed(&req, Some(me_id), |_| None, super::RECENT, 4, 0).await.unwrap_or_default();
    }
    let totp = api(&req, acc::totp_status, &[], &[]).await;
    let passkeys = api(&req, crate::passkeys::list, &[], &[]).await["passkeys"].as_array().cloned().unwrap_or_default();
    let keys = api(&req, acc::list_api_keys, &[], &[]).await["api_keys"].as_array().cloned().unwrap_or_default();
    let blocks = api(&req, soc::my_blocks, &[], &[]).await["blocks"].as_array().cloned().unwrap_or_default();
    let saved = api(&req, ntf::list_saved, &[], &[]).await["saved_searches"].as_array().cloned().unwrap_or_default();
    let discord = api(&req, acc::discord_verify_status, &[], &[]).await;
    // Social settings and comments waiting for approval (talk/).
    let soc = crate::talk::prefs::of(&req.app, me_id).await;
    let held_list = if crate::talk::ready() {
        req.app
            .db
            .all(
                "SELECT cm.id, cm.media_id, cm.body, u.username, m.title FROM media_comments cm JOIN media_items m ON m.id=cm.media_id JOIN users u ON u.id=cm.user_id WHERE m.user_id=$1 AND cm.held_at IS NOT NULL ORDER BY cm.created_at DESC LIMIT 50",
                &[me_id.into()],
            )
            .await
    } else {
        vec![]
    };
    let held_count = held_list.len();
    // Channel extras (channel/): what the pickers offer.
    let chx = crate::channel::load(&req.app, me_id).await;
    let mp = [me_id.into()];
    let (my_videos, my_posts, my_colls, my_series) = tokio::join!(
        req.app.db.all("SELECT id, title FROM media_items WHERE user_id=$1 AND deleted_at IS NULL AND media_kind='video' ORDER BY created_at DESC LIMIT 150", &mp),
        req.app.db.all("SELECT id, title FROM media_items WHERE user_id=$1 AND deleted_at IS NULL ORDER BY created_at DESC LIMIT 150", &mp),
        req.app.db.all("SELECT id, name FROM media_collections WHERE user_id=$1 ORDER BY created_at DESC LIMIT 100", &mp),
        req.app.db.all("SELECT id, title AS name FROM series WHERE user_id=$1 ORDER BY id DESC LIMIT 100", &mp)
    );
    // Wallpaper picker: the viewer's own image posts.
    let my_images = req.app.db.all("SELECT id, title FROM media_items WHERE user_id=$1 AND deleted_at IS NULL AND media_kind='image' ORDER BY created_at DESC LIMIT 150", &mp).await;
    let tags = json_list(u.get("featured_tags")).as_array().map(|a| a.iter().filter_map(|t| t.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let adult_ok = tobool(u.get("adult_content_consent")) || !u["age_verified_at"].is_null();
    let owner = tobool(u.get("site_owner"));
    let sections = [
        ("profile", "Profile"),
        ("appearance", "Appearance"),
        ("channel-look", "Channel look"),
        ("channel-extras", "Channel page"),
        ("account", "Account"),
        ("security", "Security"),
        ("devices", "Devices & sync"),
        ("privacy", "Privacy"),
        ("alerts", "Notifications"),
        ("playback", "Playback"),
        ("social", "Social"),
        ("integrations", "Integrations"),
        ("developer", "Developer"),
    ];
    let body = html! {
        main.page.settings data-page="settings" {
            div.page-head { div.grow { h1 { "Settings" } p { "Signed in as @" (s(u, "username")) } } }
            div.set-layout {
                nav.set-nav { @for (id, l) in sections { a href=(format!("#{id}")) { (l) } } }
                div.set-main {
                    (card("profile", "eye", "Profile", "What people see on your channel.", html! {
                        div.avatar-row {
                            (super::social::avatar(u, "lg"))
                            label.btn { (icon("camera")) "Change photo" input type="file" accept="image/*" #avatar-file hidden; }
                        }
                        form data-form="profile" {
                            div.row2 {
                                div.field { label { "Display name" } input name="display_name" maxlength="80" value=(s(u, "display_name")); }
                                div.field { label { "Headline" } input name="profile_headline" maxlength="120" value=(s(u, "profile_headline")); }
                            }
                            div.field { label { "Bio" } textarea name="bio" rows="3" maxlength="500" { (s(u, "bio")) } }
                            div.field { label { "Quote (shown under your name)" } input name="profile_quote" maxlength="160" value=(s(u, "profile_quote")); }
                            div.row2 {
                                div.field { label { "Website" } input name="website_url" type="url" value=(s(u, "website_url")); }
                                div.field { label { "Location" } input name="location_label" maxlength="80" value=(s(u, "location_label")); }
                            }
                            div.row2 {
                                div.field { label { "Featured tags" } input name="featured_tags" value=(tags) placeholder="art, travel"; }
                                div.field { label { "Channel color" } input name="profile_color" type="color" value=(u.s("profile_color").unwrap_or_else(|| "#e8455f".into())); }
                            }
                            div.checks {
                                (check("public_profile", "Public channel", tobool(u.get("public_profile"))))
                                (check("show_liked_count", "Show like count", tobool(u.get("show_liked_count"))))
                                (check("show_collections", "Show collections", tobool(u.get("show_collections"))))
                                (check("show_recent_uploads", "Show recent uploads", tobool(u.get("show_recent_uploads"))))
                                (check("show_friends", "Show friends", tobool(u.get("show_friends"))))
                            }
                            div.form-foot { span.err {} button.btn.primary { "Save profile" } }
                        }
                    }))
                    (card("appearance", "spark", "Appearance", "How Nyxframe looks for you. Changes preview instantly and save on their own.", html! {
                        form.look-form data-look="site" data-autosave {
                            @if let Some(ps) = looks["gallery"].as_array().filter(|a| !a.is_empty()) {
                                div.presets {
                                    span.presets-label { "Quick looks" }
                                    @for pr in ps {
                                        button.preset type="button" data-preset=(pr["patch"].to_string()) title=(s(pr, "note")) { b { (s(pr, "title")) } small { (s(pr, "note")) } }
                                    }
                                }
                            }
                            div.look-preview aria-label="Preview" {
                                div.look-preview-bar { span.dot-r {} span.dot-y {} span.dot-g {} small { "Preview — the whole page follows along" } }
                                div.grid.look-grid {
                                    @for m in &samples { (super::card(m, false, None)) }
                                    @for i in samples.len()..4 { a.card href="#" tabindex="-1" { div.poster.ph style=(format!("--ph:{}", i)) {} div.t { "Sample post" } div.s { "you · 1.2K views" } } }
                                }
                            }
                            h3 { "Theme" }
                            div.look-grid2 {
                                fieldset.look-field {
                                    legend { "Mode" }
                                    div.seg.theme-seg role="radiogroup" {
                                        @for (v, l) in [("system", "Match device"), ("dark", "Dark"), ("light", "Light")] {
                                            label.seg-opt.theme-opt { input type="radio" name="theme_mode" value=(v) checked[cur("theme_mode") == v]; span { i.theme-sw data-sw=(v) {} (l) } }
                                        }
                                    }
                                }
                            }
                            div.field.look-color {
                                label { "Accent color" }
                                div.color-row {
                                    @let a = cur("accent_color");
                                    @for c in ACCENTS { button.swatch.on[a == *c] type="button" data-swatch=(c) style=(format!("--sw:{c}")) aria-label=(format!("Accent {c}")) {} }
                                    input type="color" name="accent_color" value=(nyxframe_forms::look::hex(&a).unwrap_or_else(|| "#e8455f".into())) aria-label="Custom accent";
                                }
                            }
                            div.row2 {
                                (color_opt("accent_secondary", "Second accent (gradients)", &cur("accent_secondary"), "#ff8a5c", "Auto"))
                                (color_opt("gallery_bg_color", "Page tint", &cur("gallery_bg_color"), "#1a1440", "None"))
                            }
                            h3 { "Cards and grid" }
                            div.look-grid2 {
                                (seg("grid_density", "Density", &cur("grid_density"), &[("compact", "Compact", "More, smaller cards"), ("comfortable", "Comfortable", ""), ("wide", "Wide", "Fewer, bigger cards")]))
                                (seg("grid_layout", "Layout", &cur("grid_layout"), &[("grid", "Even grid", ""), ("masonry", "Masonry", "Images keep their own shape")]))
                                (seg("card_aspect_ratio", "Thumbnail shape", &cur("card_aspect_ratio"), &[("16:9", "16:9", ""), ("4:3", "4:3", ""), ("1:1", "Square", ""), ("3:4", "Portrait", ""), ("free", "Original", "")]))
                                (seg("column_gap", "Spacing", &cur("column_gap"), &[("none", "None", ""), ("tight", "Tight", ""), ("normal", "Normal", ""), ("wide", "Airy", "")]))
                                (seg("card_info_display", "Titles", &cur("card_info_display"), &[("below", "Below", ""), ("overlay", "On image", ""), ("minimal", "Title only", ""), ("hidden", "Hidden", "")]))
                                (seg("card_hover_effect", "Hover", &cur("card_hover_effect"), &[("lift", "Lift", ""), ("zoom", "Zoom", ""), ("glow", "Glow", ""), ("reveal", "Reveal", "Titles fade in"), ("none", "None", "")]))
                                (seg("media_border_style", "Frame", &cur("media_border_style"), &[("none", "None", ""), ("soft", "Soft", ""), ("crisp", "Crisp", ""), ("glow", "Glow", ""), ("neon", "Neon", "")]))
                            }
                            h3 { "Browsing" }
                            div.row2 {
                                div.field {
                                    label { "Default sort" }
                                    select name="default_sort" {
                                        @for (v, l) in [("new", "Newest"), ("popular", "Most liked"), ("views", "Most viewed"), ("downloads", "Most downloaded"), ("old", "Oldest")] { option value=(v) selected[cur("default_sort") == v] { (l) } }
                                    }
                                }
                                (range("items_per_page", "Posts per page", 12.0, 60.0, 6.0, curn("items_per_page"), ""))
                            }
                            div.toggles {
                                (toggle("open_original_in_new_tab", "Open originals in a new tab", "Clicking an image opens the full file in a new tab instead of the viewer.", pref("open_original_in_new_tab", false)))
                                (toggle("reduce_motion", "Reduce motion", "No hover animations, trailers or hover previews.", pref("reduce_motion", false)))
                            }
                            h3 { "Theme studio" }
                            div.look-grid2 {
                                (seg("theme_schedule", "Day and night", &cur("theme_schedule"), &[("off", "Use Mode above", ""), ("night", "Light by day, dark at night", "Light 07:00–19:00 on your clock")]))
                                (seg("surface_material", "Surfaces", &cur("surface_material"), &[("standard", "Standard", ""), ("glass", "Glass", "Frosted panels"), ("solid", "Solid", "No see-through"), ("oled", "OLED black", "True black for OLED screens")]))
                            }
                            input type="hidden" name="tz_offset_min" data-tz value="0";
                            div.row2 {
                                (color_opt("theme_bg", "Background", &cur("theme_bg"), "#101820", "Theme"))
                                (color_opt("theme_text", "Text", &cur("theme_text"), "#f2f2f2", "Theme"))
                            }
                            div.row2 {
                                (color_opt("theme_panel", "Panels", &cur("theme_panel"), "#1a2430", "Same as background"))
                                (color_opt("player_bar_color", "Player progress bar", &cur("player_bar_color"), "#e8455f", "Accent"))
                            }
                            p.dim.small { "Your own background and text colours apply when the text stays readable (4.5:1 contrast)." }
                            h3 { "Reading" }
                            div.look-grid2 {
                                (seg("text_size", "Text size", &cur("text_size"), &[("90", "90%", ""), ("100", "100%", ""), ("110", "110%", ""), ("120", "120%", ""), ("130", "130%", "")]))
                                (seg("line_spacing", "Line spacing", &cur("line_spacing"), &[("normal", "Normal", ""), ("relaxed", "Relaxed", ""), ("airy", "Airy", "")]))
                                (seg("reading_width", "Text width", &cur("reading_width"), &[("narrow", "Narrow", "Shorter lines"), ("normal", "Normal", ""), ("wide", "Full", "")]))
                                (seg("card_title_lines", "Card titles", &cur("card_title_lines"), &[("1", "1 line", ""), ("2", "2 lines", ""), ("3", "3 lines", "")]))
                                (seg("card_radius", "Corners", &cur("card_radius"), &[("sharp", "Sharp", ""), ("soft", "Soft", ""), ("round", "Round", "")]))
                                (seg("focus_ring", "Keyboard focus", &cur("focus_ring"), &[("normal", "Normal", ""), ("strong", "Strong", "Thick, high-contrast outline")]))
                                (seg("vision_palette", "Colour vision", &cur("vision_palette"), &[("normal", "Standard", ""), ("protan", "Protan", "Red-weak"), ("deutan", "Deutan", "Green-weak"), ("tritan", "Tritan", "Blue-weak")]))
                                (seg("gallery_font", "Font", &cur("gallery_font"), &[("system", "Sans", ""), ("serif", "Serif", ""), ("rounded", "Rounded", ""), ("mono", "Mono", ""), ("readable", "Readable", "Wide letters, clear shapes")]))
                            }
                            h3 { "Atmosphere" }
                            div.look-grid2 {
                                (seg("ambient_layer", "Ambient layer", &cur("ambient_layer"), &[("none", "None", ""), ("snow", "Snow", ""), ("stars", "Stars", ""), ("fireflies", "Fireflies", "")]))
                                (seg("logo_style", "Logo", &cur("logo_style"), &[("classic", "Classic", ""), ("outline", "Outline", ""), ("glow", "Glow", ""), ("pulse", "Pulse", "")]))
                                (seg("player_skin", "Player controls", &cur("player_skin"), &[("classic", "Classic", ""), ("minimal", "Minimal", ""), ("floating", "Floating", "A frosted bar above the video")]))
                                (seg("player_bar_size", "Progress bar", &cur("player_bar_size"), &[("thin", "Thin", ""), ("normal", "Normal", ""), ("thick", "Thick", "")]))
                            }
                            div.row2 {
                                label.field { span { "Wallpaper" } select name="wallpaper_media_id" { option value="0" { "None" } @for r in &my_images { @let id = r.i("id").unwrap_or(0); option value=(id) selected[id as f64 == curn("wallpaper_media_id")] { (r.s("title").filter(|t| !t.is_empty()).unwrap_or_else(|| format!("Image #{id}"))) } } } }
                                (range("wallpaper_dim", "Wallpaper dimming", 0.2, 0.9, 0.05, curn("wallpaper_dim"), ""))
                            }
                            div.row2 {
                                div.field {
                                    label { "Start page" }
                                    select name="start_page" {
                                        @for (v, l) in [("home", "Home"), ("following", "Following"), ("library", "My Library"), ("browse", "Browse")] { option value=(v) selected[cur("start_page") == v] { (l) } }
                                    }
                                }
                            }
                            div.toggles {
                                (toggle("calm_mode", "Calm mode", "Hides view counts and hover previews, and stops anything moving.", pref("calm_mode", false)))
                                (toggle("accent_follow_video", "Accent follows the video", "On a video page, buttons and links take the video's own colour.", pref("accent_follow_video", false)))
                            }
                            details.look-css {
                                summary { "Personal CSS" span.dim { " — only you see it" } }
                                div.field { textarea name="custom_css" rows="6" maxlength="4000" spellcheck="false" placeholder=".card .t { letter-spacing: .02em }" { (cur("custom_css")) } }
                            }
                            div.form-foot { span.err {} span.dim.look-state {} button.btn type="button" data-look-reset { "Reset to defaults" } }
                        }
                    }))
                    (card("channel-look", "eye", "Channel look", "How your channel page looks to everyone who visits it.", html! {
                        form.look-form data-look="channel" data-autosave {
                            @if let Some(ps) = looks["profile"].as_array().filter(|a| !a.is_empty()) {
                                div.presets {
                                    span.presets-label { "Quick looks" }
                                    @for pr in ps {
                                        button.preset type="button" data-preset=(pr["patch"].to_string()) title=(s(pr, "note")) { b { (s(pr, "title")) } small { (s(pr, "note")) } }
                                    }
                                }
                            }
                            div.ch-mini-wrap {
                                div.channel.ch-mini {
                                    div.ch-backdrop aria-hidden="true" {}
                                    section.ch-hero {
                                        div.ch-banner aria-hidden="true" { i {} i {} i {} }
                                        div.ch-id {
                                            div.ch-av { (super::social::avatar(u, "")) }
                                            div.ch-who {
                                                h1.ch-name { (u.s("display_name").unwrap_or_else(|| s(u, "username"))) }
                                                div.ch-handle { "@" (s(u, "username")) @if let Some(h) = u.s("profile_headline") { " · " (h) } }
                                            }
                                            div.ch-stats { span.ch-stat { b { "128" } i { "posts" } } span.ch-stat { b { "2.4K" } i { "followers" } } span.ch-stat { b { "96" } i { "following" } } }
                                        }
                                    }
                                }
                                a.link href=(format!("/users/{}", s(u, "username"))) { "Open your channel →" }
                            }
                            h3 { "Layout" }
                            div.look-grid2 {
                                (seg("profile_layout", "Page layout", &cur("profile_layout"), &[("spotlight", "Spotlight", "Big header, video rows"), ("magazine", "Magazine", "Two-column editorial"), ("stack", "Stack", "One clean column"), ("split", "Split", "Profile on the side"), ("mosaic", "Mosaic", "Dense tile wall"), ("timeline", "Timeline", "A list, newest first")]))
                                (seg("profile_hero_alignment", "Header alignment", &cur("profile_hero_alignment"), &[("split", "Split", ""), ("start", "Left", ""), ("center", "Center", "")]))
                                (seg("profile_featured_panel", "Show first", &cur("profile_featured_panel"), &[("uploads", "Uploads", ""), ("collections", "Collections", ""), ("friends", "Friends", "")]))
                                (seg("profile_content_focus", "Focus", &cur("profile_content_focus"), &[("balanced", "Balanced", "Uses “Show first”"), ("gallery", "Gallery", "Bigger media"), ("collections", "Collections", ""), ("social", "Social", "Friends up top")]))
                            }
                            h3 { "Header" }
                            div.look-grid2 {
                                (seg("profile_banner_style", "Banner", &cur("profile_banner_style"), &[("gradient", "Gradient", ""), ("mesh", "Mesh", ""), ("aurora", "Aurora", ""), ("spotlight", "Spotlight", ""), ("frame", "Frame", ""), ("poster", "Poster", "")]))
                                (seg("profile_header_style", "Profile card", &cur("profile_header_style"), &[("solid", "Solid", ""), ("glass", "Glass", ""), ("blur", "Frosted", ""), ("gradient", "Gradient", ""), ("transparent", "None", "")]))
                                (seg("profile_avatar_shape", "Avatar", &cur("profile_avatar_shape"), &[("circle", "Circle", ""), ("rounded", "Rounded", ""), ("square", "Square", "")]))
                                (seg("profile_name_style", "Name", &cur("profile_name_style"), &[("display", "Bold", ""), ("gradient", "Gradient", ""), ("glow", "Glow", ""), ("outline", "Outline", "")]))
                                (seg("profile_stat_style", "Stats", &cur("profile_stat_style"), &[("tiles", "Tiles", ""), ("ribbon", "Ribbon", ""), ("minimal", "Minimal", "")]))
                            }
                            h3 { "Panels and media" }
                            div.look-grid2 {
                                (seg("profile_card_style", "Panels", &cur("profile_card_style"), &[("glass", "Glass", ""), ("solid", "Solid", ""), ("outline", "Outline", ""), ("elevated", "Raised", ""), ("soft", "Soft", ""), ("edge", "Edge", "")]))
                                (seg("profile_surface_style", "Section headings", &cur("profile_surface_style"), &[("standard", "Standard", ""), ("quiet", "Quiet", ""), ("contrast", "Bold", ""), ("editorial", "Editorial", "")]))
                                (seg("profile_media_shape", "Thumbnails", &cur("profile_media_shape"), &[("soft", "Rounded", ""), ("crisp", "Sharp", ""), ("poster", "Poster", "Tall 2:3")]))
                                (seg("profile_social_layout", "Friends", &cur("profile_social_layout"), &[("rail", "Rail", ""), ("cards", "Cards", ""), ("compact", "Compact", "")]))
                            }
                            div.row2 {
                                (range("profile_surface_opacity", "Panel opacity", 0.2, 1.0, 0.05, curn("profile_surface_opacity"), ""))
                                (range("profile_surface_blur", "Panel blur", 0.0, 24.0, 1.0, curn("profile_surface_blur"), "px"))
                            }
                            h3 { "Colors and backdrop" }
                            div.row2 {
                                (color_opt("profile_bg_color", "Channel color", &cur("profile_bg_color"), &u.s("profile_color").unwrap_or_else(|| "#e8455f".into()), "Uses profile color"))
                                (range("profile_backdrop_strength", "Backdrop strength", 0.0, 0.55, 0.01, curn("profile_backdrop_strength"), ""))
                            }
                            div.field { label { "Backdrop image URL" } input type="url" name="profile_backdrop_image_url" value=(cur("profile_backdrop_image_url")) placeholder="https://… (a wide image works best)"; }
                            div.toggles {
                                (toggle("profile_show_follow_counts", "Show follower counts", "Followers and following on your channel.", pref("profile_show_follow_counts", true)))
                                (toggle("profile_show_joined_date", "Show when you joined", "", pref("profile_show_joined_date", true)))
                            }
                            div.form-foot { span.err {} span.dim.look-state {} button.btn type="button" data-look-reset { "Reset channel look" } }
                        }
                    }))
                    (card("account", "gear", "Account", "Age check and your password.", html! {
                        @if adult_ok { p.ok { (icon("check")) " Age verified — 18+ posts are visible to you." } }
                        @else {
                            form data-form="age" {
                                div.row2 {
                                    div.field { label { "Birthdate" } input type="date" name="birthdate" required; }
                                    div.field.end { (check("confirm_over_18", "I am 18 or older", false)) }
                                }
                                div.form-foot { span.err {} button.btn { "Verify age" } }
                            }
                        }
                        hr;
                        form data-form="password" {
                            div.row2 {
                                div.field { label { "Current password" } input type="password" name="old_password" autocomplete="current-password" required; }
                                div.field { label { "New password" } input type="password" name="new_password" autocomplete="new-password" minlength="8" required; }
                            }
                            div.form-foot { span.err {} button.btn { "Change password" } }
                        }
                    }))
                    (card("passkeys", "key", "Passkeys", "Sign in with Face ID, Touch ID or your device's screen lock -- no password. Also the way back in if you forget your password.", html! {
                        div #passkeys {
                            @if passkeys.is_empty() { p.dim data-passkey-only { "No passkeys yet." } }
                            @for pk in &passkeys {
                                div.row2.passkey-row {
                                    div { b { (s(pk, "name")) } br; small.dim { "Added " (s(pk, "created_at").get(..10).unwrap_or("")) @if !pk["last_used_at"].is_null() { " · last used " (s(pk, "last_used_at").get(..10).unwrap_or("")) } } }
                                    div.field.end { button.btn.sm.danger data-passkey-delete=(pk.i("id").unwrap_or(0)) { "Remove" } }
                                }
                            }
                            div.row2 data-passkey-only hidden {
                                div.field { label { "Name" } input #passkey-name placeholder="e.g. iPhone" maxlength="60"; }
                                div.field.end { button.btn.primary data-passkey-register data-name-from="#passkey-name" { "Add a passkey" } }
                            }
                            p.dim data-passkey-missing hidden { "This browser can't make passkeys (it needs a secure connection and passkey support)." }
                        }
                    }))
                    (card("channel-extras", "film", "Channel page", "A trailer, a start-here pick, your own shelves, a status, and stats for visitors.", html! {
                        form #channel-extras-form data-channel-extras {
                            (pick("trailer", "Trailer (plays muted at the top of your channel)", chx.trailer, &my_videos, "title"))
                            (pick("start_post", "Start here: a post for new visitors", chx.start_post, &my_posts, "title"))
                            (pick("start_series", "Start here: a series", chx.start_series, &my_series, "name"))
                            h3.sub { "Shelves" }
                            p.dim { "Up to 6 rows shown above your uploads, in this order. Each can be for everyone, followers, friends or only you." }
                            @for i in 0..crate::channel::MAX_SHELVES {
                                @let sh = chx.shelves.get(i).cloned().unwrap_or_default();
                                div.shelf-row data-shelf=(i) {
                                    select name="kind" aria-label="Shelf content" {
                                        option value="" { "— empty —" }
                                        @for (k, l) in [("uploads", "Latest uploads"), ("videos", "Videos"), ("pictures", "Pictures"), ("collection", "A collection"), ("series", "A series"), ("likes", "Things I liked")] { option value=(k) selected[sh.kind == k] { (l) } }
                                    }
                                    select name="ref" aria-label="Which collection or series" {
                                        option value="0" { "—" }
                                        optgroup label="Collections" { @for r in &my_colls { @let id = r.i("id").unwrap_or(0); option value=(id) selected[sh.kind == "collection" && sh.r#ref == id] { (r.s("name").unwrap_or_default()) } } }
                                        optgroup label="Series" { @for r in &my_series { @let id = r.i("id").unwrap_or(0); option value=(id) selected[sh.kind == "series" && sh.r#ref == id] { (r.s("name").unwrap_or_default()) } } }
                                    }
                                    input name="title" placeholder="Title (optional)" maxlength="60" value=(sh.title);
                                    select name="vis" aria-label="Who sees it" { @for (k, l) in [("public", "Everyone"), ("followers", "Followers"), ("friends", "Friends"), ("me", "Only me")] { option value=(k) selected[sh.vis == k || (sh.vis.is_empty() && k == "public")] { (l) } } }
                                }
                            }
                            h3.sub { "Status" }
                            div.btn-row {
                                input name="status_text" placeholder="e.g. On a break until June" maxlength="80" value=(chx.status.text);
                                input name="status_until" type="date" aria-label="Status ends" value=[(chx.status.until > 0).then(|| chrono::DateTime::from_timestamp(chx.status.until, 0).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default())];
                            }
                            p.dim { "While a status is set you're left out of \u{201c}people to follow\u{201d} suggestions." }
                            label.check { input type="checkbox" name="show_stats" checked[chx.show_stats]; span { "Show channel stats (views, likes, hours watched, top tags; updated nightly)" } }
                            label.check { input type="checkbox" name="show_calendar" checked[chx.show_calendar]; span { "Show an upload calendar" } }
                            div.btn-row { button.btn.primary type="submit" { "Save channel page" } a.btn href=(format!("/@{}", s(u, "username"))) { "View channel" } }
                        }
                        h3.sub { "Look templates" }
                        p.dim { "Save your channel look (Channel look above) as a template, share it in the gallery, or wear someone else's." }
                        form.btn-row #tpl-save { input name="name" placeholder="Template name" maxlength="40" required; label.check { input type="checkbox" name="public"; span { "Share in the gallery" } } button.btn type="submit" { "Save my look" } }
                        div #tpl-list data-templates { p.dim { "Loading templates…" } }
                        h3.sub { "Verified links" }
                        p.dim { "Put " code { (format!("<a rel=\"me\" href=\"{}/users/{}\">", req.origin(), s(u, "username"))) } " on your site (or a " code { "/.well-known/nyxframe.txt" } " file with " code { (format!("nyxframe:{}", s(u, "username"))) } "), then check it here." }
                        ul.nx-list #verified-links { @for v in &chx.verified { li.nx-row { span { "✓ " (v.url) } button.btn.sm data-unverify=(v.url) { "Remove" } } } }
                        form.btn-row #verify-form { input name="url" type="url" placeholder="https://your-site.example" required; button.btn type="submit" { "Check link" } }
                    }))
                    (card("devices", "devices", "Devices & sync", "Where you're signed in, what each device keeps offline, and how they stay in step.", html! {
                        div #devices data-devices {
                            p.dim { "Loading your devices…" }
                        }
                        div.btn-row {
                            button.btn #devices-others { "Sign out all other devices" }
                            button.btn.danger #devices-all { "Sign out everywhere" }
                        }
                        h3.sub { "Offline videos on your devices" }
                        div #device-downloads { p.dim { "Nothing saved for offline yet." } }
                        h3.sub { "Player settings" }
                        label.check { input type="checkbox" #player-own; " Use this device's own player settings (speed, captions, volume, keys) instead of the synced ones" }
                        p.dim { "Progress, your queue, notes, hidden posts and settings update on every device the moment they change. When two devices disagree, the newest change wins and a finished video stays finished." }
                    }))
                    (card("security", "shield", "Two-factor sign-in", "Ask for a code from an authenticator app when you sign in.", html! {
                        div #totp data-enabled=(tobool(totp.get("enabled"))) {
                            @if tobool(totp.get("enabled")) {
                                p.ok { (icon("check")) " On · " (totp.i("recovery_codes_remaining").unwrap_or(0)) " recovery codes left" }
                                form data-form="totp-disable" {
                                    div.row2 { div.field { label { "Password to turn off" } input type="password" name="password" required; } div.field.end { button.btn.danger { "Turn off" } } }
                                    span.err {}
                                }
                            } @else {
                                button.btn.primary #totp-start { "Set up two-factor" }
                                div #totp-enroll hidden {
                                    p { "Add this key to your authenticator app, then enter the 6-digit code." }
                                    div.field { label { "Setup key" } input #totp-secret readonly; }
                                    a.link #totp-uri href="#" { "Open in authenticator app" }
                                    form data-form="totp-confirm" { div.row2 { div.field { label { "Code" } input name="code" inputmode="numeric" autocomplete="one-time-code" required; } div.field.end { button.btn.primary { "Turn on" } } } span.err {} }
                                }
                                pre #totp-codes hidden {}
                            }
                        }
                    }))
                    (card("privacy", "users", "Blocked and muted", "Blocked people can't see or message you. Muted people stay quiet in your feeds.", html! {
                        @if blocks.is_empty() { p.dim { "Nobody blocked or muted." } }
                        div.people.compact {
                            @for b in &blocks {
                                @let bu = &b["user"];
                                div.person {
                                    a.who href=(format!("/users/{}", s(bu, "username"))) { (super::social::avatar(bu, "")) div { b { (bu.s("display_name").unwrap_or_else(|| s(bu, "username"))) } span { (s(b, "kind")) "ed" } } }
                                    div.acts { button.btn.sm data-unblock=(bu.i("id").unwrap_or(0)) data-kind=(s(b, "kind")) { "Undo" } }
                                }
                            }
                        }
                    }))
                    (card("alerts", "bell", "Notifications", "Push alerts on this device, and alerts for saved searches.", html! {
                        div.row-actions { button.btn #push-toggle { (icon("bell")) "Enable push on this device" } span.dim #push-state {} }
                        h3 { "Saved searches" }
                        @if saved.is_empty() { p.dim { "Save a search from the search page to get alerts for new matches." } }
                        div.list {
                            @for sv in &saved {
                                @let sid = sv.i("id").unwrap_or(0);
                                @let muted = tobool(sv.get("notifications_muted"));
                                div.li {
                                    b { (s(sv, "name")) }
                                    span.grow {}
                                    @let pinned = tobool(sv.get("pin_home"));
                                    button.btn.sm data-saved-pin=(sid) data-pinned=(pinned) { @if pinned { "Unpin from Home" } @else { "Pin to Home" } }
                                    button.btn.sm data-saved-mute=(sid) data-muted=(muted) { @if muted { "Unmute" } @else { "Mute" } }
                                    button.iconbtn data-saved-delete=(sid) aria-label="Delete" { (icon("trash")) }
                                }
                            }
                        }
                    }))
                    (card("playback", "film", "Playback", "Previews and trailers on your devices.", html! {
                        form data-form="prefs" data-autosave {
                            div.toggles {
                                (toggle("autoplay_previews", "Hover previews and trailers", "Play a short preview when you rest on a video, and the home page trailer.", pref("autoplay_previews", true)))
                                (toggle("muted_previews", "Start previews muted", "Turn off to hear previews (after you've clicked anywhere on the page).", pref("muted_previews", true)))
                                (toggle("blur_video_previews", "Blur video thumbnails", "Until you hover or open them.", pref("blur_video_previews", false)))
                                (toggle("player_low_power", "Low-power playback", "720p at most, no ambient glow and no scrub pictures: easier on the battery.", pref("player_low_power", false)))
                            }
                            div.form-foot { span.err {} span.dim.look-state {} }
                        }
                        h3.sub { "Player keys" }
                        p.dim.small { "Your own key for any of these, on every computer you sign in on. Leave one empty for the usual key." }
                        form.keys-form data-api-form="/api/me/settings" data-method="PATCH" data-done="Saved" {
                            div.kind-grid {
                                @for (action, default, label) in crate::user_settings::PLAYER_KEYS {
                                    @let mine = u["user_settings"]["player_keys"][action].as_str().unwrap_or("");
                                    label.field { span { (label) } input type="text" name=(format!("player_keys.{action}")) value=(mine) placeholder=(default) maxlength="12" autocomplete="off" spellcheck="false"; }
                                }
                            }
                            button.btn type="submit" { "Save keys" }
                        }
                    }))
                    @if crate::talk::ready() {
                        (card("social", "users", "Comments, messages & notifications", "Who can comment, what gets held for you, presence, read receipts, and when you hear about things.", html! {
                            form data-api-form="/api/me/social" data-method="PUT" data-done="Saved" {
                                h3.sub { "Comments on your posts" }
                                label.check { input type="checkbox" name="comments_followers_only" checked[soc.comments_followers_only]; span { "Only followers can comment" } }
                                label.field { span { "Slow mode" } select name="comments_slow_secs" data-num {
                                    @for (v, l) in [(0, "Off"), (30, "One comment every 30 s"), (60, "Every minute"), (300, "Every 5 minutes"), (900, "Every 15 minutes")] { option value=(v) selected[soc.comments_slow_secs == v] { (l) } }
                                } }
                                label.field { span { "Hold comments with these words for my approval (comma separated)" } textarea name="held_words" rows="2" maxlength="1600" { (soc.held_words.join(", ")) } }
                                @if held_count > 0 { p { a href="#held-list" { (held_count) " comment" @if held_count != 1 { "s" } " waiting for you" } } }
                                h3.sub { "Messages" }
                                label.field { span { "Fold away messages with these words, without a notification" } textarea name="dm_muted_words" rows="2" maxlength="1600" { (soc.dm_muted_words.join(", ")) } }
                                label.check { input type="checkbox" name="read_receipts" checked[soc.read_receipts]; span { "Read receipts: let people see when I've read their messages" } }
                                h3.sub { "Presence" }
                                label.check { input type="checkbox" name="presence" checked[soc.presence]; span { "Show friends when I'm online and what I'm watching (watch together from their Library)" } }
                                h3.sub { "Notifications" }
                                div.kind-grid {
                                    @for k in crate::talk::prefs::OPTIONAL_KINDS {
                                        label.check { input type="checkbox" name="notify_on[]" value=(k) checked[!soc.notify_off.iter().any(|x| x == k)]; span { (k.replace('_', " ")) } }
                                    }
                                }
                                div.btn-row {
                                    label.field { span { "Quiet hours from" } select name="quiet_from" data-num { @for h in 0..24 { option value=(h) selected[soc.quiet_from == h] { (format!("{h:02}:00")) } } } }
                                    label.field { span { "to" } select name="quiet_to" data-num { @for h in 0..24 { option value=(h) selected[soc.quiet_to == h] { (format!("{h:02}:00")) } } } }
                                    input type="hidden" name="tz_offset_min" data-tz;
                                }
                                p.dim { "Same hour twice = no quiet hours. Notifications still arrive in the app; only the pushes wait." }
                                label.field { span { "Pushes" } select name="push_mode" {
                                    option value="instant" selected[soc.push_mode == "instant"] { "Right away" }
                                    option value="digest" selected[soc.push_mode == "digest"] { "Likes, follows and new uploads in one summary at 18:00" }
                                } }
                                div.btn-row { button.btn.primary type="submit" { "Save" } }
                            }
                            @if !held_list.is_empty() {
                                h3.sub #held-list { "Held comments" }
                                ul.nx-list { @for c in &held_list {
                                    li.nx-row { span.grow { b { "@" (s(c, "username")) } " on " a href=(format!("/media/{}", c.i("media_id").unwrap_or(0))) { (c.s("title").unwrap_or_else(|| "a post".into())) } ": " (s(c, "body")) }
                                        button.btn.sm data-api=(format!("/api/comments/{}/approve", c.i("id").unwrap_or(0))) data-reload { "Approve" }
                                        button.btn.sm data-delete-comment=(c.i("id").unwrap_or(0)) { "Delete" } }
                                } }
                            }
                        }))
                    }
                    (card("integrations", "send", "Discord", "Get a message in your own server when your uploads get likes or comments, and verify your account.", html! {
                        form data-form="prefs" {
                            div.field { label { "Discord webhook URL" } input type="url" name="discord_webhook_url" value=(prefs["discord_webhook_url"].as_str().unwrap_or("")) placeholder="https://discord.com/api/webhooks/…"; }
                            div.form-foot { span.err {} button.btn { "Save webhook" } }
                        }
                        hr;
                        @if tobool(discord.get("verified")) {
                            p.ok { (icon("check")) " Verified as " b { (discord.s("discord_username").or(discord.s("discord_user_id")).unwrap_or_default()) } }
                            button.btn.sm #discord-unlink { "Unlink" }
                        } @else {
                            div #discord {
                                div.row2 {
                                    @if tobool(discord.get("dm_available")) {
                                        div.field { label { "Your Discord user ID" } input #discord-id inputmode="numeric" placeholder="123456789012345678"; }
                                    }
                                    div.field.end {
                                        @if tobool(discord.get("dm_available")) { button.btn data-discord-start="dm" { "Send code by DM" } }
                                        button.btn data-discord-start="webhook" { "Send code to webhook" }
                                    }
                                }
                                form data-form="discord-confirm" hidden[discord["pending"].is_null()] { div.row2 { div.field { label { "Code" } input name="code" required; } div.field.end { button.btn.primary { "Verify" } } } }
                                span.err {}
                            }
                        }
                    }))
                    (card("developer", "spark", "Developer and data", "API keys for scripts, and a copy of everything you've posted.", html! {
                        form data-form="api-key" { div.row2 { div.field { label { "New key label" } input name="label" maxlength="80" placeholder="My script"; } div.field.end { button.btn { (icon("plus")) "Create key" } } } span.err {} }
                        pre #new-key hidden {}
                        div.list {
                            @for k in &keys {
                                div.li { b { (s(k, "label")) } span.dim { " · created " (super::ago(&s(k, "created_at"))) @if let Some(l) = k.s("last_used_at") { " · used " (super::ago(&l)) } } span.grow {} button.iconbtn data-revoke-key=(k.i("id").unwrap_or(0)) aria-label="Revoke" { (icon("trash")) } }
                            }
                        }
                        hr;
                        div.row-actions {
                            a.btn href="/api/me/export" download { (icon("download")) "Download my data" }
                            a.btn href="/api-docs" { "API docs" }
                            @if owner { a.btn href="/api/ai/vision/training/export" download { (icon("download")) "AI training export" } }
                        }
                    }))
                }
            }
            (boot(&json!({ "settings": prefs, "defaults": defaults, "vapid": Value::Null })))
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t("Settings"), body))
}
