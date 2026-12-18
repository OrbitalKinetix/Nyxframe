//! Import YouTube subscriptions from a Google Takeout file
//! (`subscriptions.csv`: Channel Id, Channel Url, Channel Title; or the older
//! `subscriptions.json`). This only reads the file and lists the channels
//! with whether you already follow them; following then goes through the
//! normal playlist follow (one channel at a time, only new videos, with all
//! of its limits), so the import can never start hundreds of downloads.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::HashSet;

const MAX_CHANNELS: usize = 500;
const MAX_BYTES: usize = 2 * 1024 * 1024;

/// (channel id, title) pairs from a Takeout file's text.
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen = HashSet::new();
    let valid = |id: &str| id.len() == 24 && id.starts_with("UC") && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if text.trim_start().starts_with('[') {
        if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) {
            for it in items {
                let id = it.pointer("/snippet/resourceId/channelId").and_then(Value::as_str).unwrap_or("").to_string();
                let title = it.pointer("/snippet/title").and_then(Value::as_str).unwrap_or("").to_string();
                if valid(&id) && seen.insert(id.clone()) {
                    out.push((id, crate::util::cut(title.trim(), 120)));
                }
            }
        }
        out.truncate(MAX_CHANNELS);
        return out;
    }
    for line in text.lines() {
        let cols = split_csv(line);
        let Some(id) = cols.first().map(|c| c.trim().to_string()) else { continue };
        if !valid(&id) || !seen.insert(id.clone()) {
            continue;
        }
        let title = cols.get(2).cloned().unwrap_or_default();
        out.push((id, crate::util::cut(title.trim(), 120)));
        if out.len() >= MAX_CHANNELS {
            break;
        }
    }
    out
}

/// One CSV line (quotes and doubled quotes).
fn split_csv(line: &str) -> Vec<String> {
    let (mut cols, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => cols.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    cols.push(cur);
    cols
}

/// POST /api/me/subscriptions/parse (multipart `file`, or JSON `{ text }`)
/// -> `{ channels: [{ channel_id, title, url, following }] }`.
pub async fn read(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    if crate::upgrades::off("subs_import") {
        return Err(Reply::err(503, "Importing subscriptions is switched off right now."));
    }
    req.app.rate_check(&format!("subs-import:{}", uid(&user)), 10, 3600).await?;
    let text = match req.file("file") {
        Some(f) if f.data.len() <= MAX_BYTES => String::from_utf8_lossy(&f.data).into_owned(),
        Some(_) => return Err(Reply::err(413, "That file is too big for a subscriptions list.")),
        None => req.js("text").filter(|t| t.len() <= MAX_BYTES).unwrap_or_default(),
    };
    let found = parse(&text);
    if found.is_empty() {
        return Err(Reply::err(400, "No YouTube channels found. Choose subscriptions.csv from your Google Takeout (YouTube and YouTube Music > subscriptions)."));
    }
    let ids: Vec<String> = found.iter().map(|(i, _)| i.clone()).collect();
    let followed: HashSet<String> = req
        .app
        .db
        .all("SELECT channel_id FROM playlist_imports WHERE user_id=$1 AND archived_at IS NULL AND channel_id = ANY($2)", &[uid(&user).into(), crate::db::P::TextArray(ids)])
        .await
        .iter()
        .filter_map(|r| r.s("channel_id"))
        .collect();
    let list: Vec<Value> = found
        .into_iter()
        .map(|(id, title)| json!({ "channel_id": id, "title": if title.is_empty() { id.clone() } else { title }, "url": format!("https://www.youtube.com/channel/{id}"), "following": followed.contains(&id) }))
        .collect();
    Ok(Reply::ok(json!({ "channels": list })))
}

#[cfg(test)]
mod tests {
    #[test]
    fn takeout_csv_and_json() {
        let csv = "Channel Id,Channel Url,Channel Title\nUCabcdefghijklmnopqrstuv,http://www.youtube.com/channel/UCabcdefghijklmnopqrstuv,\"Cats, Dogs \"\"and\"\" more\"\nbad,x,y\nUCabcdefghijklmnopqrstuv,dup,dup\n";
        let got = super::parse(csv);
        assert_eq!(got, vec![("UCabcdefghijklmnopqrstuv".to_string(), "Cats, Dogs \"and\" more".to_string())]);
        let js = r#"[{"snippet":{"title":"Nyx","resourceId":{"channelId":"UC0123456789abcdefghijkl"}}}]"#;
        assert_eq!(super::parse(js)[0].1, "Nyx");
    }
}
