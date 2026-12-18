//! Crowd moments: times mentioned in this post's comments (the site's own
//! and the imported YouTube ones), grouped by `nyxframe_player::moments`.

use crate::app::App;
use crate::db::J;
use nyxframe_player::moments::{self, Comment};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(120);
static CACHE: LazyLock<Mutex<HashMap<i64, (Instant, Arc<Value>)>>> = LazyLock::new(Default::default);

/// Drops a post's cached moments (a comment was added or removed).
pub fn forget(id: i64) {
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
}

fn external(doc: &Value, out: &mut Vec<Comment>) {
    for c in doc["comments"].as_array().into_iter().flatten() {
        let one = |c: &Value| Comment { text: c.s("body").unwrap_or_default(), author: c.s("author").unwrap_or_default(), likes: c.i("likes").unwrap_or(0) };
        out.push(one(c));
        for r in c["replies"].as_array().into_iter().flatten() {
            out.push(one(r));
        }
    }
}

/// `[{ start, count, samples: [{ text, author }] }]` for the player.
pub async fn load(app: &App, id: i64) -> Value {
    if let Some((at, v)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
        if at.elapsed() < TTL {
            return (**v).clone();
        }
    }
    let params = [id.into()];
    let held = if crate::talk::ready() { " AND cm.held_at IS NULL" } else { "" };
    let own_sql = format!(
        "SELECT cm.body, CASE WHEN u.public_profile THEN COALESCE(u.display_name, u.username) ELSE u.username END AS author, \
           (SELECT COUNT(*) FROM media_comment_reactions r WHERE r.comment_id = cm.id) AS likes \
         FROM media_comments cm JOIN users u ON u.id = cm.user_id WHERE cm.media_id = $1{held} ORDER BY cm.created_at LIMIT 500"
    );
    let own_q = app.db.all(
        &own_sql,
        &params,
    );
    let (own, ext) = tokio::join!(own_q, crate::external_comments::load(app, id));
    let mut all: Vec<Comment> = own.iter().map(|r| Comment { text: r.s("body").unwrap_or_default(), author: r.s("author").unwrap_or_default(), likes: r.i("likes").unwrap_or(0) }).collect();
    external(&ext, &mut all);
    let list = moments::extract(&all, None);
    let v = Value::Array(
        list.iter()
            .map(|m| json!({ "start": m.start, "count": m.count, "samples": m.samples.iter().map(|s| json!({ "text": s.text, "author": s.author })).collect::<Vec<_>>() }))
            .collect(),
    );
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() > 2000 {
        cache.retain(|_, (t, _)| t.elapsed() < TTL);
    }
    cache.insert(id, (Instant::now(), Arc::new(v.clone())));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_threads_and_replies() {
        let doc = json!({ "comments": [ { "body": "1:00 wow", "author": "a", "likes": 3, "replies": [ { "body": "1:01 yes", "author": "b", "likes": 1 } ] } ] });
        let mut out = Vec::new();
        external(&doc, &mut out);
        assert_eq!(out.len(), 2);
        let m = moments::extract(&out, None);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].count, 2);
    }
}
