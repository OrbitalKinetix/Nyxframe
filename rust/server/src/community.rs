//! The community Discord server panel ("Join us on Discord"): server icon,
//! name, description, members online and in total, and the invite button.
//!
//! The numbers come from Discord's public invite endpoint
//! (`/invites/<code>?with_counts=true`, no token), fetched by a background
//! loop every 5 minutes and kept in memory, so a page never waits on Discord
//! and Discord sees one request per 5 minutes however busy the site is.
//! Until the first fetch lands (or if Discord can't be reached) the panel
//! shows the server's name and description without counts.
//!
//! Served as part of the pages (home, Apps) and as JSON at
//! `GET /api/community/discord` for the apps. `GALLERY_DISCORD_INVITE`
//! overrides the invite code.

use crate::app::AppRef;
use crate::http::{R, Reply, Req};
use maud::{Markup, html};
use serde_json::{Value, json};
use std::sync::RwLock;
use std::time::Duration;

/// The invite the panel's button opens.
pub const DEFAULT_INVITE: &str = "6Q7K7qSwkp";

#[derive(Clone, Debug, PartialEq)]
pub struct Community {
    pub name: String,
    pub description: String,
    pub icon_url: Option<String>,
    pub members: Option<u64>,
    pub online: Option<u64>,
    pub invite_url: String,
    /// Unix seconds of the last good fetch (0 = never).
    pub updated_at: i64,
}

fn invite_code() -> String {
    std::env::var("GALLERY_DISCORD_INVITE").ok().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| DEFAULT_INVITE.to_string())
}

/// What the panel shows before Discord has answered.
fn fallback() -> Community {
    Community {
        name: "Midnight Gravity Observatory".into(),
        description: "A laid-back hangout for good chats, great music and game nights. Pull up a chair and make yourself at home.".into(),
        icon_url: None,
        members: None,
        online: None,
        invite_url: format!("https://discord.gg/{}", invite_code()),
        updated_at: 0,
    }
}

static STATE: RwLock<Option<Community>> = RwLock::new(None);

/// The latest panel data (never blocks on the network).
pub fn current() -> Community {
    STATE.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(fallback)
}

/// Discord's invite JSON -> panel data.
pub fn parse(v: &Value, code: &str) -> Option<Community> {
    let g = v.get("guild")?;
    let id = g.get("id")?.as_str()?;
    let name = g.get("name")?.as_str()?.trim().to_string();
    let icon_url = g.get("icon").and_then(Value::as_str).map(|h| {
        let ext = if h.starts_with("a_") { "gif" } else { "png" };
        format!("https://cdn.discordapp.com/icons/{id}/{h}.{ext}?size=128")
    });
    let description = g
        .get("description")
        .and_then(Value::as_str)
        .or_else(|| v.pointer("/profile/description").and_then(Value::as_str))
        .map(tidy)
        .unwrap_or_default();
    let n = |k: &str| v.get(k).and_then(Value::as_u64);
    Some(Community {
        name,
        description,
        icon_url,
        members: n("approximate_member_count").or_else(|| v.pointer("/profile/member_count").and_then(Value::as_u64)),
        online: n("approximate_presence_count").or_else(|| v.pointer("/profile/online_count").and_then(Value::as_u64)),
        invite_url: format!("https://discord.gg/{code}"),
        updated_at: crate::util::now(),
    })
}

/// Discord descriptions are often typed without a space after a full stop
/// ("home.Chat"); this puts one back.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let chars: Vec<char> = s.trim().chars().collect();
    for (i, c) in chars.iter().enumerate() {
        out.push(*c);
        if matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_some_and(|n| n.is_uppercase()) && chars.get(i.wrapping_sub(1)).is_some_and(|p| p.is_lowercase()) {
            out.push(' ');
        }
    }
    out
}

async fn fetch(app: &AppRef) -> Option<Community> {
    let code = invite_code();
    let resp = app
        .http
        .get(format!("https://discord.com/api/v10/invites/{code}?with_counts=true"))
        .header("User-Agent", "NyxframeBot (community panel, 1.0)")
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        println!("[nyxframe] community panel: Discord answered {}", resp.status());
        return None;
    }
    parse(&resp.json::<Value>().await.ok()?, &code)
}

/// Background refresher: now, then every 5 minutes (a failed fetch keeps
/// the last good data and retries in a minute).
pub fn start(app: &AppRef) {
    let app = app.clone();
    tokio::spawn(async move {
        loop {
            let wait = match fetch(&app).await {
                Some(c) => {
                    let changed = STATE.read().map(|s| s.as_ref().map(|o| (o.members, o.online, &o.name)) != Some((c.members, c.online, &c.name))).unwrap_or(true);
                    *STATE.write().unwrap_or_else(|e| e.into_inner()) = Some(c);
                    if changed {
                        // Cached anonymous pages carry the panel.
                        crate::pages::mark_pages_stale();
                    }
                    300
                }
                None => 60,
            };
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    });
}

pub fn to_json(c: &Community) -> Value {
    json!({
        "name": c.name,
        "description": c.description,
        "icon_url": c.icon_url,
        "members": c.members,
        "online": c.online,
        "invite_url": c.invite_url,
        "updated_at": c.updated_at,
    })
}

/// GET /api/community/discord
pub async fn api(_req: Req) -> R<Reply> {
    Ok(Reply::ok(to_json(&current())).header("Cache-Control", "public, max-age=120, stale-while-revalidate=600"))
}

fn count(n: u64) -> String {
    match n {
        0..=9_999 => {
            let s = n.to_string();
            if s.len() > 3 { format!("{},{}", &s[..s.len() - 3], &s[s.len() - 3..]) } else { s }
        }
        10_000..=999_999 => format!("{:.1}k", n as f64 / 1000.0).replace(".0k", "k"),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0).replace(".0M", "M"),
    }
}

/// Discord's mark (their brand kit's "Clyde" glyph), for the button.
fn discord_mark() -> Markup {
    html! {
        svg.dc-mark viewBox="0 0 24 24" aria-hidden="true" {
            path fill="currentColor" d="M20.32 4.37A19.8 19.8 0 0 0 15.39 2.8a.07.07 0 0 0-.08.04c-.21.38-.45.87-.61 1.25a18.3 18.3 0 0 0-5.49 0 12.6 12.6 0 0 0-.62-1.25.08.08 0 0 0-.08-.04 19.7 19.7 0 0 0-4.93 1.53.07.07 0 0 0-.03.03C.53 9.05-.32 13.58.1 18.06a.08.08 0 0 0 .03.05 19.9 19.9 0 0 0 6 3.03.08.08 0 0 0 .08-.03c.46-.63.87-1.3 1.22-2a.08.08 0 0 0-.04-.1 13 13 0 0 1-1.87-.9.08.08 0 0 1 0-.13l.37-.29a.07.07 0 0 1 .08-.01c3.93 1.8 8.18 1.8 12.06 0a.07.07 0 0 1 .08 0l.37.3a.08.08 0 0 1 0 .13c-.6.35-1.22.65-1.87.9a.08.08 0 0 0-.04.1c.36.7.77 1.36 1.22 2a.08.08 0 0 0 .08.03 19.8 19.8 0 0 0 6-3.03.08.08 0 0 0 .04-.05c.5-5.18-.84-9.68-3.55-13.66a.06.06 0 0 0-.03-.03ZM8.02 15.33c-1.18 0-2.16-1.09-2.16-2.42s.96-2.42 2.16-2.42c1.21 0 2.18 1.1 2.16 2.42 0 1.33-.96 2.42-2.16 2.42Zm7.97 0c-1.18 0-2.15-1.09-2.15-2.42s.95-2.42 2.15-2.42c1.21 0 2.18 1.1 2.16 2.42 0 1.33-.95 2.42-2.16 2.42Z" {}
        }
    }
}

/// The panel. `compact` = one line of stats and a smaller card (Apps page).
pub fn panel(compact: bool) -> Markup {
    let c = current();
    let initials: String = c.name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect();
    html! {
        section.community.compact[compact] aria-label="Our Discord server" {
            div.dc-icon {
                @if let Some(u) = &c.icon_url { img src=(u) alt="" width="72" height="72" loading="lazy" decoding="async" referrerpolicy="no-referrer"; }
                @else { span { (initials) } }
            }
            div.dc-body {
                div.dc-kicker { (discord_mark()) "Our Discord server" }
                h2 { (c.name) }
                @if !c.description.is_empty() { p.dc-desc { (c.description) } }
                div.dc-stats {
                    @if let Some(o) = c.online { span.dc-online { i {} b { (count(o)) } " online" } }
                    @if let Some(m) = c.members { span.dc-members { i {} b { (count(m)) } @if m == 1 { " member" } @else { " members" } } }
                }
            }
            a.btn.dc-join href=(c.invite_url) target="_blank" rel="noopener" { (discord_mark()) "Join the server" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_discords_invite_reply() {
        let v: Value = serde_json::from_str(
            r#"{"code":"6Q7K7qSwkp","guild":{"id":"1574955719332200588","name":"Midnight Gravity Observatory","icon":"f59370f415f7369db2eeb755e2af4485",
            "description":"Make yourself at home.Chat, chill."},"approximate_member_count":16,"approximate_presence_count":15}"#,
        )
        .unwrap();
        let c = parse(&v, "6Q7K7qSwkp").unwrap();
        assert_eq!(c.name, "Midnight Gravity Observatory");
        assert_eq!(c.description, "Make yourself at home. Chat, chill.");
        assert_eq!(c.icon_url.as_deref(), Some("https://cdn.discordapp.com/icons/1574955719332200588/f59370f415f7369db2eeb755e2af4485.png?size=128"));
        assert_eq!((c.members, c.online), (Some(16), Some(15)));
        assert_eq!(c.invite_url, "https://discord.gg/6Q7K7qSwkp");
    }

    #[test]
    fn counts_read_well() {
        assert_eq!(count(16), "16");
        assert_eq!(count(1234), "1,234");
        assert_eq!(count(12_000), "12k");
        assert_eq!(count(12_345), "12.3k");
        assert_eq!(count(2_500_000), "2.5M");
    }

    #[test]
    fn panel_renders_without_data() {
        let html = panel(false).into_string();
        assert!(html.contains("Midnight Gravity Observatory"));
        assert!(html.contains("https://discord.gg/6Q7K7qSwkp"));
        assert!(!html.contains("online"));
    }
}
