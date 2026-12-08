//! Pages for the watching features: premiere countdowns, the series panel
//! and series pages, Nyx Channels, "Who's watching?" (profiles), notes and
//! the hidden / muted list. Server-rendered like every page; the page
//! module (web/) brings the moving parts (countdown, channel playback,
//! profile switching, undo buttons).

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::pages::{Head, card, icon, layout, signed_in, title_of};
use maud::{Markup, html};
use serde_json::Value;

fn when(at: f64) -> String {
    // Shown until the page module puts it in the viewer's own time zone.
    let secs = at as i64;
    let (d, r) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (y, m, day) = civil(d);
    format!("{y:04}-{m:02}-{day:02} {:02}:{:02} UTC", r / 3600, (r % 3600) / 60)
}

/// Days since 1970-01-01 -> (year, month, day).
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The page of a premiere that hasn't started.
pub async fn premiere_countdown(req: &Req, user: Option<&Value>, p: &super::premieres::Info, item: Option<&Value>) -> R<Reply> {
    let viewer = user.map(uid);
    let reminded = match viewer {
        Some(v) => req.app.db.opt("SELECT 1 AS x FROM premiere_reminders WHERE media_id=$1 AND user_id=$2", &[p.id.into(), v.into()]).await.is_some(),
        None => false,
    };
    let count = req.app.db.opt("SELECT COUNT(*) AS n FROM premiere_reminders WHERE media_id=$1", &[p.id.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
    let who = item.and_then(|i| i.s("display_name").or(i.s("username"))).unwrap_or_default();
    let owner = viewer == Some(p.user_id);
    let body = html! {
        main.page.premiere #premiere data-id=(p.id) data-at=(p.at) data-until=(p.until) {
            div.premiere-card {
                img.premiere-poster src=(format!("/api/media/{}/thumb.webp?w=1440", p.id)) alt="" onerror="this.remove()";
                div.premiere-info {
                    div.kicker { (icon("clock")) "Premiere" }
                    h1 { (p.title) }
                    @if !who.is_empty() { p.dim { "by " (who) } }
                    div.countdown aria-live="polite" { span.cd-num data-cd { "…" } }
                    p.dim { "Starts " time datetime=(p.at) data-local-time { (when(p.at)) } ". Everyone watches together from the first second, with live chat." }
                    div.actions {
                        @if user.is_some() {
                            button.btn.primary.on[reminded] data-premiere-remind=(p.id) { (icon("bell")) span { @if reminded { "Reminder set" } @else { "Remind me" } } }
                        } @else {
                            a.btn.primary href=(format!("/login?next=/media/{}", p.id)) { (icon("bell")) "Sign in to get a reminder" }
                        }
                        @if owner { a.btn href=(format!("/studio?edit={}", p.id)) { (icon("edit")) "Change the time" } }
                    }
                    @if count > 0 { p.dim { (count) @if count == 1 { " person is" } @else { " people are" } " waiting" } }
                }
            }
        }
    };
    Ok(layout(req, user, "", Head { title: format!("Premiere: {}", p.title), description: Some(format!("Premieres {}", when(p.at))), image: Some(format!("/api/media/{}/thumb.webp?w=1440", p.id)) }, body))
}

/// The "Series" box beside the player (episode n of m, previous / next, all episodes).
pub fn series_panel(s: &Value, current: i64) -> Markup {
    let sid = s.i("id").unwrap_or(0);
    html! {
        section.series-panel data-series=(sid) data-current=(current) {
            div.side-head {
                h3 { a href=(format!("/series/{sid}")) { (s.s("title").unwrap_or_else(|| "Series".into())) } }
                span.dim { "Episode " (s.i("episode").unwrap_or(1)) " of " (s.i("count").unwrap_or(1)) }
            }
            div.series-nav {
                @if let Some(p) = s.i("prev") { a.btn.sm href=(format!("/media/{p}")) { "‹ Previous" } }
                a.btn.sm href=(format!("/series/{sid}")) { "All episodes" }
                @if let Some(n) = s.i("next") { a.btn.sm.primary href=(format!("/media/{n}")) { "Next episode ›" } }
            }
            label.check.binge { input type="checkbox" data-binge; " Binge: play episodes back to back" }
        }
    }
}

/// GET /series/{series_id}.
pub async fn series_page(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let Some(sid) = req.pi("series_id") else { return crate::pages::not_found(&req).await };
    let Some((s, eps)) = super::series::detail(&req, sid, viewer).await else { return crate::pages::not_found(&req).await };
    let mine = viewer.is_some() && viewer == s.i("user_id");
    let ids: Vec<i64> = eps.iter().filter_map(|m| m.i("id")).collect();
    let body = html! {
        main.page {
            div.page-head {
                div.grow {
                    h1 #series-title data-series=(sid) contenteditable=[mine.then_some("plaintext-only")] { (s.s("title").unwrap_or_default()) }
                    p { (eps.len()) " episodes · by " a href=(format!("/users/{}", s.s("username").unwrap_or_default())) { (s.s("display_name").or(s.s("username")).unwrap_or_default()) } }
                }
                @if let Some(first) = ids.first() { a.btn.primary href=(format!("/media/{first}")) { (icon("play")) "Play from episode 1" } }
                @if !ids.is_empty() { button.btn data-queue-all=(ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")) { (icon("plus")) "Queue all" } }
            }
            div.grid.episodes {
                @for (i, m) in eps.iter().enumerate() {
                    div.episode { span.ep-num { (i + 1) } (card(m, false, None)) }
                }
            }
        }
    };
    Ok(layout(&req, user.as_ref(), "", Head { title: s.s("title").unwrap_or_else(|| "Series".into()), description: Some(format!("{} episodes", eps.len())), image: eps.first().and_then(|m| m.s("thumb_url")) }, body))
}

/// GET /channels: every channel with what's on now.
pub async fn channels_page(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let chans = super::channels::list(&req.app).await;
    let mut on = Vec::new();
    for (slug, title) in &chans {
        if let Some(v) = super::channels::now(&req.app, slug, title, 1).await {
            on.push(v);
        }
    }
    let body = html! {
        main.page.channels {
            div.page-head { div.grow { h1 { "Channels" } p { "Always on, like TV: everyone tuned in sees the same moment. A new line-up every day." } } }
            @if on.is_empty() { div.empty { "No channels yet: they fill up as videos are posted." } }
            div.channel-grid {
                @for c in &on {
                    @let cur = &c["current"];
                    a.channel-tile href=(format!("/channels/{}", c.s("slug").unwrap_or_default())) data-remaining=[cur.f("remaining")] {
                        div.poster { img src=(cur.s("thumb_url").unwrap_or_default()) alt="" loading="lazy"; span.live-dot { "LIVE" } }
                        div.t { (c.s("title").unwrap_or_default()) }
                        div.s { "Now: " (cur.s("title").unwrap_or_default()) }
                        @if let Some(n) = c["next"].get(0) { div.s.dim { "Next: " (n.s("title").unwrap_or_default()) } }
                    }
                }
            }
        }
    };
    Ok(layout(&req, user.as_ref(), "/channels", Head { title: "Channels".into(), description: Some("Always-on Nyxframe channels".into()), image: None }, body))
}

/// GET /channels/{slug}: the channel's player (the page module keeps it on schedule).
pub async fn channel_page(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let slug = req.p("slug");
    let chans = super::channels::list(&req.app).await;
    let Some((_, title)) = chans.iter().find(|(s, _)| *s == slug) else { return crate::pages::not_found(&req).await };
    let Some(v) = super::channels::now(&req.app, &slug, title, 4).await else { return crate::pages::not_found(&req).await };
    let cur = &v["current"];
    let body = html! {
        main.page.channel #channel data-slug=(slug) data-state=(v.to_string()) {
            div.channel-stage {
                div #channel-player { img.poster-fallback src=(cur.s("thumb_url").unwrap_or_default()) alt=""; }
            }
            div.channel-side {
                div.page-head { div.grow { h1 { span.live-dot { "LIVE" } " " (title) } } a.btn href="/channels" { "All channels" } }
                div.channel-now { b { "Now playing" } a href=(cur.s("url").unwrap_or_default()) { (cur.s("title").unwrap_or_default()) } }
                ol.channel-next {
                    @for n in v["next"].as_array().into_iter().flatten() {
                        li { a href=(n.s("url").unwrap_or_default()) { (n.s("title").unwrap_or_default()) } span.dim data-starts-in=[n.f("starts_in")] {} }
                    }
                }
            }
        }
    };
    Ok(layout(&req, user.as_ref(), "/channels", Head { title: format!("{title} · Channels"), description: Some(format!("Watch {title} live on Nyxframe")), image: cur.s("thumb_url") }, body))
}

/// GET /profiles: "Who's watching?"
pub async fn profiles_page(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/profiles")) };
    let body = html! {
        main.page.profiles #profiles data-next=(req.q("next").filter(|n| n.starts_with('/')).unwrap_or_else(|| "/".into())) {
            h1 { "Who's watching?" }
            p.dim { "Each profile has its own history, recommendations, Continue watching, queue and notes. Kids profiles never show 18+ posts." }
            div.profile-grid { div.empty { "Loading…" } }
            button.btn #profile-add hidden { (icon("plus")) "Add a profile" }
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t("Who's watching?"), body))
}

/// GET /library/notes: every timestamp note, newest first.
pub async fn notes_page(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/library/notes")) };
    let v = uid(&user);
    let p = super::profiles::active(&req.app, Some(v)).await;
    let offset = req.qi("offset").unwrap_or(0).max(0);
    let notes = super::notes::all_notes(&req.app, v, p.id, 100, offset).await;
    let body = html! {
        main.page.notes-page {
            div.page-head { div.grow { h1 { "Notes" } p { "Moments you marked while watching. Press N in the player to add one." } } a.btn href="/library" { "My Library" } }
            @if notes.is_empty() { div.empty { "No notes yet." } }
            ul.note-list {
                @for n in &notes {
                    @let at = n.f("at_seconds").unwrap_or(0.0);
                    li.note data-note=(n.i("id").unwrap_or(0)) {
                        a.note-thumb href=(format!("/media/{}?t={}", n.i("media_id").unwrap_or(0), at as i64)) { img src=(format!("/api/media/{}/thumb.webp?w=320", n.i("media_id").unwrap_or(0))) alt="" loading="lazy"; span.stamp { (nyxframe_player::policy::format_time(at)) } }
                        div.grow { b { (n.s("title").unwrap_or_else(|| "Untitled".into())) } p { (n.s("label").unwrap_or_default()) } }
                        button.iconbtn.sm data-note-delete=(n.i("id").unwrap_or(0)) title="Delete note" aria-label="Delete note" { (icon("trash")) }
                    }
                }
            }
            @if notes.len() == 100 { div.more { a.btn href=(format!("/library/notes?offset={}", offset + 100)) { "Older notes" } } }
        }
    };
    Ok(layout(&req, Some(&user), "/library", Head::t("Notes"), body))
}

/// GET /settings/hidden: hidden posts, muted tags and creators, each with undo.
pub async fn hidden_page(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/settings/hidden")) };
    let v = uid(&user);
    let p = super::profiles::active(&req.app, Some(v)).await;
    let f = super::hide::filters(&req.app, v, p.id).await;
    let posts = if f.hidden {
        req.app
            .db
            .all(
                "SELECT m.id, COALESCE(NULLIF(m.title, ''), 'Untitled') AS title FROM hidden_media h JOIN media_items m ON m.id=h.media_id AND m.deleted_at IS NULL \
                 WHERE h.user_id=$1 AND h.profile_id=$2 ORDER BY h.created_at DESC LIMIT 200",
                &[v.into(), p.id.into()],
            )
            .await
    } else {
        Vec::new()
    };
    let creators = if f.creators.is_empty() {
        Vec::new()
    } else {
        req.app.db.all("SELECT id, username FROM users WHERE id = ANY($1)", &[crate::db::P::IntArray(f.creators.to_vec())]).await
    };
    let body = html! {
        main.page.hidden-page {
            div.page-head { div.grow { h1 { "Hidden & muted" } p { "Posts you said you're not interested in, and tags and people you muted. They stay out of Home, Browse, search and Up next." } } }
            section {
                h2 { "Muted tags" }
                @if f.tags.is_empty() { p.dim { "None. Mute a tag from a post's tag menu." } }
                div.chips { @for t in &f.tags { span.chip { "#" (t) button.iconbtn.sm data-unmute-tag=(t) aria-label="Unmute" { (icon("x")) } } } }
            }
            section {
                h2 { "Muted people" }
                @if creators.is_empty() { p.dim { "None." } }
                div.chips { @for c in &creators { span.chip { "@" (c.s("username").unwrap_or_default()) button.iconbtn.sm data-unmute-creator=(c.i("id").unwrap_or(0)) aria-label="Unmute" { (icon("x")) } } } }
            }
            section {
                h2 { "Hidden posts" }
                @if posts.is_empty() { p.dim { "None." } }
                ul.hidden-list { @for m in &posts { li { a href=(format!("/media/{}", m.i("id").unwrap_or(0))) { (title_of(m)) } button.btn.sm data-unhide=(m.i("id").unwrap_or(0)) { "Show again" } } } }
            }
        }
    };
    Ok(layout(&req, Some(&user), "/settings", Head::t("Hidden & muted"), body))
}

/// The Home rows of upcoming premieres (empty when there are none).
pub fn premieres_row(items: &[Value]) -> Markup {
    if items.is_empty() {
        return html! {};
    }
    html! {
        section.row.premieres-row {
            div.row-head { h2 { "Premieres" } }
            div.strip {
                div.track {
                    @for p in items {
                        @let id = p.i("id").unwrap_or(0);
                        a.card.premiere-card-sm href=(format!("/media/{id}")) data-premiere-at=[p.f("at")] {
                            div.poster { img src=(p.s("thumb_url").unwrap_or_default()) alt="" loading="lazy"; span.badge.cd data-cd { (when(p.f("at").unwrap_or(0.0))) } }
                            div.t { (p.s("title").unwrap_or_default()) }
                            div.s { (p.s("display_name").or(p.s("username")).unwrap_or_default()) }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn civil_dates() {
        assert_eq!(super::civil(0), (1970, 1, 1));
        assert_eq!(super::civil(20_429), (2025, 12, 7));
        assert_eq!(super::when(1_765_065_600.0 + 3600.0 * 13.5), "2025-12-07 13:30 UTC");
    }
}
