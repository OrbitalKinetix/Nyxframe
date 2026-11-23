//! RSS feeds, sitemap and the Open Graph preview crawlers get for /media/:id.

use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use crate::util::{cut, esc, tobool};
use serde_json::Value;

const SELECT: &str = "SELECT m.id, m.title, m.description, m.created_at, to_char(m.created_at, 'Dy, DD Mon YYYY HH24:MI:SS') AS pub_date FROM media_items m";
const PUBLIC: &str = "m.deleted_at IS NULL AND m.visibility='public' AND m.is_adult=false AND (m.publish_at IS NULL OR m.publish_at <= now())";

fn item(origin: &str, r: &Value) -> String {
    let id = r.i("id").unwrap_or(0);
    let link = format!("{origin}/media/{id}");
    let thumb = format!("{origin}/api/media/{id}/thumb?w=800");
    format!(
        "  <item>\n    <title>{}</title>\n    <link>{}</link>\n    <guid isPermaLink=\"true\">{}</guid>\n    <pubDate>{}</pubDate>\n    <description>{}</description>\n    <enclosure url=\"{}\" type=\"image/webp\" />\n  </item>",
        esc(&r.s("title").unwrap_or_else(|| format!("Post #{id}"))),
        esc(&link),
        esc(&link),
        esc(&format!("{} +0000", r.s("pub_date").unwrap_or_default())),
        esc(&r.s("description").unwrap_or_default()),
        esc(&thumb)
    )
}

fn feed(origin: &str, title: &str, desc: &str, path: &str, rows: &[Value]) -> Reply {
    let items = rows.iter().map(|r| item(origin, r)).collect::<Vec<_>>().join("\n");
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\">\n<channel>\n  <title>{}</title>\n  <link>{}</link>\n  <atom:link href=\"{}{}\" rel=\"self\" type=\"application/rss+xml\" xmlns:atom=\"http://www.w3.org/2005/Atom\" />\n  <description>{}</description>\n{items}\n</channel>\n</rss>",
        esc(title), esc(origin), esc(origin), esc(path), esc(desc)
    );
    Reply::text(200, xml, "application/rss+xml; charset=utf-8")
}

fn not_found(msg: &str) -> Reply {
    Reply::text(404, msg, "text/plain")
}

fn strip_xml(s: &str) -> String {
    crate::http::url_decode(s.strip_suffix(".xml").unwrap_or(s))
}

pub async fn site(req: Req) -> R<Reply> {
    let rows = req.app.db.all(&format!("{SELECT} WHERE {PUBLIC} ORDER BY m.created_at DESC LIMIT 50"), &[]).await;
    Ok(feed(&req.origin(), "Nyxframe", "Recent public uploads", "/feed.xml", &rows))
}

pub async fn category(req: Req) -> R<Reply> {
    let slug = strip_xml(&req.p("file"));
    let Some(c) = req.app.db.opt("SELECT id, name FROM categories WHERE slug=$1", &[slug.as_str().into()]).await else { return Err(not_found("Category not found.")) };
    let name = c.s("name").unwrap_or_default();
    let rows = req.app.db.all(&format!("{SELECT} WHERE {PUBLIC} AND {} ORDER BY m.created_at DESC LIMIT 50", crate::media::in_category("$1")), &[c.i("id").unwrap_or(0).into()]).await;
    Ok(feed(&req.origin(), &format!("Nyxframe: {name}"), &format!("Recent public uploads in {name}"), &format!("/feed/category/{slug}.xml"), &rows))
}

pub async fn user(req: Req) -> R<Reply> {
    let name = strip_xml(&req.p("file"));
    let found = req.app.db.opt("SELECT id, username, public_profile FROM users WHERE username=$1", &[name.as_str().into()]).await;
    if found.is_none() {
        // Feed readers follow a permanent redirect to the renamed user's feed.
        if let Some(now) = crate::routes::social::renamed_to(&req.app, &name).await {
            return Ok(Reply::redirect(&format!("/feed/user/{}.xml", urlencoding::encode(&now))).status(301));
        }
    }
    let Some(u) = found.filter(|u| tobool(u.get("public_profile"))) else { return Err(not_found("User not found.")) };
    let un = u.s("username").unwrap_or_default();
    let rows = req.app.db.all(&format!("{SELECT} WHERE {PUBLIC} AND m.user_id=$1 ORDER BY m.created_at DESC LIMIT 50"), &[u.i("id").unwrap_or(0).into()]).await;
    Ok(feed(&req.origin(), &format!("Nyxframe: @{un}"), &format!("Recent public uploads by @{un}"), &format!("/feed/user/{name}.xml"), &rows))
}

pub async fn tag(req: Req) -> R<Reply> {
    let tag = cut(&strip_xml(&req.p("file")).to_lowercase(), 60);
    let rows = req.app.db.all(&format!("{SELECT} WHERE {PUBLIC} AND (m.tags::jsonb ? $1) ORDER BY m.created_at DESC LIMIT 50"), &[tag.as_str().into()]).await;
    Ok(feed(&req.origin(), &format!("Nyxframe: \"{tag}\""), &format!("Recent public uploads tagged {tag}"), &format!("/feed/tag/{tag}.xml"), &rows))
}

pub async fn personal(req: Req) -> R<Reply> {
    let uid = match req.q("key") {
        Some(k) => req.app.resolve_api_key(&k).await,
        None => None,
    };
    let Some(uid) = uid else { return Err(Reply::text(401, "Invalid or revoked API key.", "text/plain")) };
    let rows = req.app.db.all(&format!("{SELECT} WHERE m.user_id=$1 AND m.deleted_at IS NULL ORDER BY m.created_at DESC LIMIT 100"), &[P::Int(uid)]).await;
    Ok(feed(&req.origin(), "My Nyxframe uploads", "All of your uploads, any visibility", "/feed/me.xml", &rows))
}

pub async fn sitemap(req: Req) -> R<Reply> {
    let origin = req.origin();
    let rows = req
        .app
        .db
        .all("SELECT id, updated_at FROM media_items WHERE deleted_at IS NULL AND visibility='public' AND is_adult=false AND (publish_at IS NULL OR publish_at <= now()) ORDER BY created_at DESC LIMIT 5000", &[])
        .await;
    let mut urls = vec![format!("  <url><loc>{}/</loc></url>", esc(&origin))];
    for r in rows {
        urls.push(format!("  <url><loc>{}/media/{}</loc><lastmod>{}</lastmod></url>", esc(&origin), r.i("id").unwrap_or(0), esc(&cut(&r.s("updated_at").unwrap_or_default(), 10))));
    }
    let xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n{}\n</urlset>", urls.join("\n"));
    Ok(Reply::text(200, xml, "application/xml; charset=utf-8"))
}
