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
    let tags = json_list(u.get("featured_tags")).as_array().map(|a| a.iter().filter_map(|t| t.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let adult_ok = tobool(u.get("adult_content_consent")) || !u["age_verified_at"].is_null();
    let owner = tobool(u.get("site_owner"));
    let sections = [
        ("profile", "Profile"),
        ("appearance", "Appearance"),
        ("channel-look", "Channel look"),
        ("account", "Account"),
        ("security", "Security"),
        ("devices", "Devices & sync"),
        ("privacy", "Privacy"),
        ("alerts", "Notifications"),
        ("playback", "Playback"),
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
                                (seg("gallery_font", "Font", &cur("gallery_font"), &[("system", "Sans", ""), ("serif", "Serif", ""), ("rounded", "Rounded", ""), ("mono", "Mono", "")]))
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
                            }
                            div.form-foot { span.err {} span.dim.look-state {} }
                        }
                    }))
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
