//! Settings: profile, account and security, privacy, notifications,
//! playback, integrations and developer tools. Each card is its own form;
//! app.js sends it to the matching /api/me endpoint.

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
    let totp = api(&req, acc::totp_status, &[], &[]).await;
    let keys = api(&req, acc::list_api_keys, &[], &[]).await["api_keys"].as_array().cloned().unwrap_or_default();
    let blocks = api(&req, soc::my_blocks, &[], &[]).await["blocks"].as_array().cloned().unwrap_or_default();
    let saved = api(&req, ntf::list_saved, &[], &[]).await["saved_searches"].as_array().cloned().unwrap_or_default();
    let discord = api(&req, acc::discord_verify_status, &[], &[]).await;
    let tags = json_list(u.get("featured_tags")).as_array().map(|a| a.iter().filter_map(|t| t.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let adult_ok = tobool(u.get("adult_content_consent")) || !u["age_verified_at"].is_null();
    let owner = tobool(u.get("site_owner"));
    let sections = [
        ("profile", "Profile"),
        ("account", "Account"),
        ("security", "Security"),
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
                                    button.btn.sm data-saved-mute=(sid) data-muted=(muted) { @if muted { "Unmute" } @else { "Mute" } }
                                    button.iconbtn data-saved-delete=(sid) aria-label="Delete" { (icon("trash")) }
                                }
                            }
                        }
                    }))
                    (card("playback", "film", "Playback and look", "How the site behaves on your devices.", html! {
                        form data-form="prefs" {
                            div.checks {
                                (check("autoplay_previews", "Play hero trailers and previews", pref("autoplay_previews", true)))
                                (check("muted_previews", "Start previews muted", pref("muted_previews", true)))
                                (check("blur_video_previews", "Blur video thumbnails", pref("blur_video_previews", false)))
                                (check("reduce_motion", "Reduce motion", pref("reduce_motion", false)))
                            }
                            div.row2 { div.field { label { "Accent color" } input type="color" name="accent_color" value=(prefs["accent_color"].as_str().unwrap_or("#e8455f")); } }
                            div.form-foot { span.err {} button.btn.primary { "Save" } }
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
            (boot(&json!({ "settings": prefs, "vapid": Value::Null })))
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t("Settings"), body))
}
