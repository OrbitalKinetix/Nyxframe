//! People directory, friends, notifications, messages and collections.

use super::{Head, ago, api, boot, grid, icon, initials, layout, not_found, s, signed_in};
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::routes::{collections as col, notify as ntf, social as soc};
use crate::util::tobool;
use maud::{Markup, html};
use serde_json::{Value, json};

fn list(v: &Value, k: &str) -> Vec<Value> {
    v[k].as_array().cloned().unwrap_or_default()
}

pub(crate) fn avatar(u: &Value, class: &str) -> Markup {
    let name = u.s("display_name").or(u.s("username")).unwrap_or_default();
    html! {
        @if let Some(av) = u.s("avatar_url") { img.avatar class=(class) src=(av) alt="" loading="lazy"; }
        @else { span.avatar class=(class) style=[u.s("profile_color").map(|c| format!("background:{c}"))] { (initials(&name)) } }
    }
}

/// One person: avatar, name, handle and an optional action area.
fn person(u: &Value, actions: Markup) -> Markup {
    let name = u.s("display_name").unwrap_or_else(|| s(u, "username"));
    html! {
        div.person {
            a.who href=(format!("/users/{}", s(u, "username"))) {
                (avatar(u, ""))
                div { b { (name) } span { "@" (s(u, "username")) } }
            }
            @if let Some(b) = u.s("profile_headline").or(u.s("bio")).filter(|b| !b.is_empty()) { p { (crate::util::cut(&b, 140)) } }
            div.acts { (actions) }
        }
    }
}

fn follow_btn(u: &Value, viewer: Option<i64>) -> Markup {
    let id = u.i("id").unwrap_or(0);
    if viewer.is_none() || viewer == Some(id) {
        return html! {};
    }
    let on = tobool(u.get("followed_by_me"));
    html! { button.btn.sm.primary[!on] data-follow=(id) data-on=(on) { @if on { "Following" } @else { "Follow" } } }
}

// ---- people --------------------------------------------------------------------------------------------
pub async fn users(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let viewer = user.as_ref().and_then(|u| u.i("id"));
    let q = req.q("q").unwrap_or_default();
    let (title, rows) = if q.trim().is_empty() {
        ("Creators to follow", list(&api(&req, soc::suggested_users, &[], &[("limit", "30".into())]).await, "users"))
    } else {
        ("Results", list(&api(&req, soc::search_users, &[], &[("q", q.clone()), ("limit", "60".into())]).await, "users"))
    };
    let body = html! {
        main.page {
            div.page-head { div.grow { h1 { "People" } p { "Find creators and friends on Nyxframe." } } }
            form.search.wide action="/users" { (icon("search")) input name="q" value=(q) placeholder="Search by name or @username" autocomplete="off"; }
            h2.sub { (title) }
            @if rows.is_empty() { div.empty { "No one found." } }
            div.people {
                @for u in &rows {
                    @let stats = html! { span.dim { (u.i("media_count").unwrap_or(0)) " posts · " (u.i("follower_count").unwrap_or(0)) " followers" } (follow_btn(u, viewer)) };
                    (person(u, stats))
                }
            }
        }
    };
    Ok(layout(&req, user.as_ref(), "", Head::t("People"), body))
}

// ---- friends -------------------------------------------------------------------------------------------
pub async fn friends(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/friends")) };
    let reqs = api(&req, soc::friend_requests, &[], &[]).await;
    let friends = list(&api(&req, soc::my_friends, &[], &[]).await, "friends");
    let incoming = list(&reqs, "incoming");
    let outgoing = list(&reqs, "outgoing");
    let body = html! {
        main.page {
            div.page-head { div.grow { h1 { "Friends" } p { "Friends can see friends-only posts and message you." } } a.btn href="/users" { (icon("plus")) "Find people" } }
            @if !incoming.is_empty() {
                h2.sub { "Requests " span.count { (incoming.len()) } }
                div.people {
                    @for r in &incoming {
                        @let rid = r.i("id").unwrap_or(0);
                        (person(&r["user"], html! {
                            button.btn.sm.primary data-friend-respond=(rid) data-action="accept" { (icon("check")) "Accept" }
                            button.btn.sm data-friend-respond=(rid) data-action="decline" { "Decline" }
                        }))
                    }
                }
            }
            h2.sub { "Your friends " span.count { (friends.len()) } }
            @if friends.is_empty() { div.empty { "No friends yet. Send a request from someone's channel page." } }
            div.people {
                @for f in &friends {
                    @let id = f.i("id").unwrap_or(0);
                    (person(f, html! { a.btn.sm href=(format!("/messages?user={id}")) { (icon("chat")) "Message" } }))
                }
            }
            @if !outgoing.is_empty() {
                h2.sub { "Sent" }
                div.people {
                    @for r in &outgoing {
                        @let rid = r.i("id").unwrap_or(0);
                        (person(&r["user"], html! { span.dim { "Sent " (ago(&s(r, "created_at"))) } button.btn.sm data-friend-respond=(rid) data-action="cancel" { "Cancel" } }))
                    }
                }
            }
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t("Friends"), body))
}

// ---- notifications -------------------------------------------------------------------------------------
pub(crate) fn notification_text(n: &Value) -> (String, String) {
    // The importer's own notices: the text says it all.
    if matches!(n.s("kind").as_deref(), Some("playlist_import") | Some("upload_ready")) {
        let href = n.i("media_id").map(|m| format!("/media/{m}")).unwrap_or_else(|| "/upload/playlists".into());
        return (n.s("preview").unwrap_or_else(|| "Your playlist import has news.".into()), href);
    }
    let who = n.s("actor_display_name").or(n.s("actor_username")).unwrap_or_else(|| "Someone".into());
    let what = match n.s("kind").as_deref().unwrap_or("") {
        "like" => "liked your post",
        "comment" => "commented on your post",
        "reply" => "replied to your comment",
        "follow" => "started following you",
        "friend_request" => "sent you a friend request",
        "friend_accept" => "accepted your friend request",
        "message" => "sent you a message",
        "mention" => "mentioned you",
        "upload" => "posted something new",
        "saved_search" => "matched one of your saved searches",
        "reaction" => "reacted to your post",
        _ => "sent you an update",
    };
    let href = match (n.s("kind").as_deref(), n.i("media_id")) {
        (_, Some(m)) => format!("/media/{m}"),
        (Some("message"), _) => format!("/messages?user={}", n.i("actor_id").unwrap_or(0)),
        (Some("friend_request") | Some("friend_accept"), _) => "/friends".into(),
        _ => n.s("actor_username").map(|u| format!("/users/{u}")).unwrap_or_else(|| "/notifications".into()),
    };
    (format!("{who} {what}"), href)
}

pub async fn notifications(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/notifications")) };
    let rows = list(&api(&req, ntf::list, &[], &[("limit", "100".into())]).await, "notifications");
    let body = html! {
        main.page.narrow {
            div.page-head { div.grow { h1 { "Notifications" } } button.btn data-read-all { (icon("check")) "Mark all read" } }
            @if rows.is_empty() { div.empty { "You're all caught up." } }
            div.notes {
                @for n in &rows {
                    @let (text, href) = notification_text(n);
                    a.note.unread[n["read_at"].is_null()] href=(href) data-note=(n.i("id").unwrap_or(0)) {
                        span.avatar { (initials(&n.s("actor_display_name").or(n.s("actor_username")).unwrap_or_default())) }
                        div {
                            b { (text) }
                            @if let Some(p) = n.s("preview").filter(|p| !p.is_empty()) { p { (crate::util::cut(&p, 160)) } }
                            span.dim { (ago(&s(n, "created_at"))) }
                        }
                        @if let Some(m) = n.i("media_id") { img.thumb src=(format!("/api/media/{m}/thumb.webp?w=320")) alt="" loading="lazy" onerror="this.remove()"; }
                    }
                }
            }
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t("Notifications"), body))
}

// ---- messages ------------------------------------------------------------------------------------------
pub async fn messages(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/messages")) };
    let threads = list(&api(&req, crate::routes::messages::threads, &[], &[]).await, "threads");
    let groups = list(&api(&req, crate::routes::messages::list_groups, &[], &[]).await, "threads");
    let friends = list(&api(&req, soc::my_friends, &[], &[]).await, "friends");
    let data = json!({ "me": user["id"], "threads": threads, "groups": groups, "friends": friends, "open_user": req.qi("user"), "open_group": req.qi("group") });
    let body = html! {
        main.chat data-page="messages" {
            aside.threads {
                div.threads-head { h1 { "Messages" } button.iconbtn #new-group title="New group" aria-label="New group" { (icon("plus")) } }
                div.thread-search { input #thread-filter placeholder="Search people" autocomplete="off"; }
                div #thread-list {}
            }
            section.convo {
                header.convo-head #convo-head { p.dim { "Pick a conversation" } }
                div.msgs #msgs { div.empty { (icon("chat")) p { "Your messages with friends and creators show up here." } } }
                form.composer #composer hidden { textarea rows="1" maxlength="2000" placeholder="Write a message…" {} button.btn.primary type="submit" aria-label="Send" { (icon("send")) } }
            }
            dialog #group-dialog {
                form method="dialog" #group-form {
                    h2 { "New group" }
                    div.field { label { "Name (optional)" } input name="name" maxlength="120"; }
                    div.field { label { "Members" } div.pick #group-members {} }
                    div.err {}
                    div.dialog-actions { button.btn value="cancel" { "Cancel" } button.btn.primary value="ok" { "Create" } }
                }
            }
            (boot(&data))
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t("Messages"), body))
}

// ---- collections ---------------------------------------------------------------------------------------
pub(crate) fn collection_tile(c: &Value) -> Markup {
    let id = c.i("id").unwrap_or(0);
    html! {
        a.coll href=(format!("/collections/{id}")) {
            div.coll-cover {
                @if let (Some(m), false) = (c.i("cover_media_id"), tobool(c.get("cover_locked"))) { img src=(format!("/api/media/{m}/thumb.webp?w=640")) alt="" loading="lazy"; }
                @else { div.coll-blank { (icon("folder")) } }
                span.badge { (c.i("item_count").unwrap_or(0)) " items" }
                @if tobool(c.get("is_smart")) { span.badge.smart { (icon("spark")) "Smart" } }
            }
            b { (s(c, "name")) }
            span.dim { @if !tobool(c.get("is_public")) { "Private · " } "by " (c.s("display_name").or(c.s("username")).unwrap_or_default()) }
        }
    }
}

pub async fn collections(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let mine = match &user {
        Some(_) => list(&api(&req, col::list, &[], &[("mine", "true".into())]).await, "collections"),
        None => vec![],
    };
    let all = list(&api(&req, col::list, &[], &[]).await, "collections");
    let me = user.as_ref().and_then(|u| u.i("id"));
    let others: Vec<Value> = all.into_iter().filter(|c| c.i("user_id") != me).collect();
    let suggestions = if user.is_some() { list(&api(&req, col::suggestions, &[], &[]).await, "suggestions") } else { vec![] };
    let cats = req.app.db.all("SELECT id, name FROM categories ORDER BY name", &[]).await;
    let shared = match me {
        Some(m) if crate::talk::ready() => req
            .app
            .db
            .all(
                "SELECT c.id, c.name, u.username AS owner, cm.accepted_at IS NOT NULL AS accepted FROM collection_members cm JOIN media_collections c ON c.id=cm.collection_id JOIN users u ON u.id=c.user_id WHERE cm.user_id=$1 ORDER BY cm.created_at DESC LIMIT 100",
                &[m.into()],
            )
            .await,
        _ => vec![],
    };
    let body = html! {
        main.page data-page="collections" {
            div.page-head {
                div.grow { h1 { "Collections" } p { "Hand-picked sets, and smart collections that fill themselves from a filter." } }
                @if user.is_some() { button.btn.primary #new-collection { (icon("plus")) "New collection" } }
            }
            @if !shared.is_empty() {
                h2.sub { "Shared with you" }
                ul.nx-list {
                    @for sc in &shared {
                        li.nx-row {
                            span.grow { a href=(format!("/collections/{}", sc.i("id").unwrap_or(0))) { b { (s(sc, "name")) } } " by @" (s(sc, "owner")) }
                            @if tobool(sc.get("accepted")) {
                                button.btn.sm data-api=(format!("/api/collections/{}/join", sc.i("id").unwrap_or(0))) data-body=r#"{"accept":false}"# data-confirm="Leave this shared collection?" data-reload { "Leave" }
                            } @else {
                                button.btn.sm.primary data-api=(format!("/api/collections/{}/join", sc.i("id").unwrap_or(0))) data-body=r#"{"accept":true}"# data-reload { "Accept" }
                                button.btn.sm data-api=(format!("/api/collections/{}/join", sc.i("id").unwrap_or(0))) data-body=r#"{"accept":false}"# data-reload { "Decline" }
                            }
                        }
                    }
                }
            }
            @if user.is_some() {
                h2.sub { "Yours" }
                @if mine.is_empty() { div.empty.small { "You haven't made any yet." } }
                div.colls { @for c in &mine { (collection_tile(c)) } }
            }
            @if !suggestions.is_empty() {
                h2.sub { "Suggested for you" }
                div.chips {
                    @for sg in &suggestions {
                        @let tag = sg.s("tag").unwrap_or_default();
                        button.chip data-suggest=(json!({ "name": format!("#{tag}"), "q": tag }).to_string()) { (icon("spark")) "#" (tag) span.dim { " · " (sg.i("count").unwrap_or(0)) } }
                    }
                }
            }
            h2.sub { "From the community" }
            @if others.is_empty() { div.empty.small { "No public collections yet." } }
            div.colls { @for c in &others { (collection_tile(c)) } }
            dialog #collection-dialog {
                form method="dialog" #collection-form {
                    h2 { "New collection" }
                    div.field { label { "Name" } input name="name" maxlength="100" required; }
                    div.field { label { "Description" } textarea name="description" rows="2" maxlength="500" {} }
                    div.field { label.check { input type="checkbox" name="is_public" checked; " Public" } }
                    div.field { label.check { input type="checkbox" name="is_smart"; " Smart — fill automatically from a filter" } }
                    div.smart-fields hidden {
                        div.row2 {
                            div.field { label { "Search words" } input name="q"; }
                            div.field { label { "Uploader" } input name="uploader" placeholder="username"; }
                        }
                        div.row2 {
                            div.field { label { "Type" } select name="media_kind" { option value="" { "Anything" } option value="video" { "Videos" } option value="image" { "Images" } } }
                            div.field { label { "Category" } select name="category_id" { option value="" { "Any" } @for c in &cats { option value=(c.i("id").unwrap_or(0)) { (s(c, "name")) } } } }
                        }
                        div.field { label { "Sort" } select name="sort" { option value="new" { "Newest" } option value="trending" { "Trending" } option value="popular" { "Most liked" } option value="views" { "Most viewed" } } }
                    }
                    div.err {}
                    div.dialog-actions { button.btn value="cancel" formnovalidate { "Cancel" } button.btn.primary value="ok" { "Create" } }
                }
            }
        }
    };
    Ok(layout(&req, user.as_ref(), "", Head::t("Collections"), body))
}

pub async fn collection(req: Req) -> R<Reply> {
    let Some(cid) = req.p("collection_id").parse::<i64>().ok() else { return not_found(&req).await };
    let user = signed_in(&req).await;
    let d = api(&req, col::detail, &[("collection_id", cid.to_string())], &[]).await;
    if d.is_null() {
        return not_found(&req).await;
    }
    let c = &d["collection"];
    let media = list(&d, "media");
    let owner = user.as_ref().and_then(|u| u.i("id")).is_some_and(|me| c.i("user_id") == Some(me));
    let body = html! {
        main.page data-page="collection" data-id=(cid) {
            div.coll-hero {
                div.grow {
                    div.kicker { @if tobool(c.get("is_smart")) { "Smart collection" } @else { "Collection" } @if !tobool(c.get("is_public")) { " · Private" } }
                    h1 { (s(c, "name")) }
                    @if let Some(dsc) = c.s("description").filter(|d| !d.is_empty()) { p { (dsc) } }
                    a.who href=(format!("/users/{}", s(c, "username"))) { (avatar(c, "sm")) span { (c.s("display_name").or(c.s("username")).unwrap_or_default()) } }
                    span.dim { " · " (media.len()) " items" }
                }
                div.acts {
                    @if !media.is_empty() { a.btn href=(format!("/api/collections/{cid}/download")) { (icon("download")) "Download all" } }
                    @if owner && crate::talk::ready() && !tobool(c.get("is_smart")) {
                        button.btn data-api=(format!("/api/collections/{cid}/members")) data-prompt="Share with which friend? (their username)" data-key="username" data-done="Invite sent" { (icon("users")) "Share with a friend" }
                    }
                }
            }
            @if media.is_empty() { div.empty { @if owner { "Add posts to this collection with the Save button on any watch page." } @else { "Nothing here yet." } } }
            @else if owner && !tobool(c.get("is_smart")) {
                div.grid {
                    @for m in &media {
                        div.removable { (super::card(m, false, None)) button.iconbtn.rm data-uncollect=(m.i("id").unwrap_or(0)) title="Remove from collection" aria-label="Remove" { (icon("x")) } }
                    }
                }
            } @else { (grid(&media)) }
        }
    };
    Ok(layout(&req, user.as_ref(), "", Head { title: s(c, "name"), description: c.s("description"), image: media.first().and_then(|m| m.s("thumb_url")) }, body))
}
