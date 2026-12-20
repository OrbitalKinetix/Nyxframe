//! Health/status, auth (register/login/2FA/logout), the signed-in account
//! (me, profile, settings, avatar, age, password, export, Discord
//! verification), TOTP and API keys.

use crate::app::{self, is_site_owner, uid, with_derived_accent};
use crate::auth;
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use crate::util::{cut, iso_now, tobool};
use serde_json::{Value, json};

pub const LOOKS: &str = include_str!("../../assets/gallery_looks.json");

fn user_out(req: &Req, user: Value) -> Value {
    let mut u = with_derived_accent(user);
    u["site_owner"] = json!(is_site_owner(&u));
    req.with_user_urls(u)
}

/// Re-read the account after a write and answer `{ user }`.
async fn refreshed(req: &Req, id: i64) -> R<Reply> {
    req.app.invalidate_user(id);
    let u = req.app.get_user(id).await.ok_or_else(|| Reply::err(404, "Account not found."))?;
    Ok(Reply::ok(json!({ "user": user_out(req, u) })))
}

// ---- health -------------------------------------------------------------------------------
pub async fn health(req: Req) -> R<Reply> {
    let s = &req.app.settings;
    Ok(Reply::ok(json!({
        "ok": true,
        "schema": s.db_schema,
        "storage_backend": s.storage_backend,
        "max_upload_bytes": s.max_upload_bytes,
        "media_page_limit": s.media_page_limit,
        "max_tags_per_upload": s.max_tags_per_upload,
        "request_id": req.header("x-request-id").unwrap_or(""),
        "server_time": iso_now(),
    })))
}

pub async fn live_checks(req: Req) -> R<Reply> {
    let s = req.app.settings.clone();
    if req.app.db.one("SELECT now() AS now", &[]).await.ok().flatten().is_none() {
        return Ok(Reply::ok(json!({
            "ok": false, "status": "offline", "backend": "image_gallery",
            "checks": [{ "id": "db", "label": "Database reachable", "ok": false, "severity": "error", "detail": "Database is unreachable." }],
            "check_map": { "api": true, "db": false },
            "snapshot": [],
            "storage_backend": s.storage_backend, "max_upload_bytes": s.max_upload_bytes, "media_page_limit": s.media_page_limit,
            "server_time": iso_now(),
        })));
    }
    let mut checks = vec![
        json!({ "id": "api", "label": "API reachable", "ok": true, "detail": "Backend responded." }),
        json!({ "id": "db", "label": "Database reachable", "ok": true, "detail": format!("Schema {} responded.", s.db_schema) }),
    ];
    if let Some(v) = req.viewer().await {
        let ok = req.app.get_user(v).await.is_some();
        checks.push(json!({ "id": "session", "label": "Login session", "ok": ok, "detail": if ok { "Signed in." } else { "Token is invalid or account is gone." } }));
    }
    let map: serde_json::Map<String, Value> = checks.iter().map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["ok"].clone())).collect();
    Ok(Reply::ok(json!({
        "ok": true, "status": "ok", "backend": "image_gallery",
        "checks": checks, "check_map": map, "snapshot": {},
        "storage_backend": s.storage_backend, "max_upload_bytes": s.max_upload_bytes, "media_page_limit": s.media_page_limit,
        "server_time": iso_now(),
    })))
}

pub async fn public_status(req: Req) -> R<Reply> {
    let db_ok = req.app.db.one("SELECT 1 AS ok", &[]).await.ok().flatten().is_some();
    let mut incidents = req.app.db.all("SELECT id, title, description, severity, started_at, resolved_at FROM status_incidents ORDER BY started_at DESC LIMIT 20", &[]).await;
    let mut active = 0;
    for r in &mut incidents {
        let resolved = !r["resolved_at"].is_null();
        r["resolved"] = json!(resolved);
        if !resolved {
            active += 1;
        }
    }
    let storage = storage_health(&req.app).await;
    Ok(Reply::ok(json!({
        "ok": db_ok && active == 0,
        "database_reachable": db_ok,
        "active_incident_count": active,
        "incidents": incidents,
        "storage": storage,
        "uptime_seconds": req.app.started.elapsed().as_secs(),
        "server_time": iso_now(),
    })))
}

/// How the media drive is doing: Linux I/O pressure plus how long a
/// directory lookup on it takes right now (capped at 2 s).
pub async fn storage_health(app: &crate::app::App) -> Value {
    let dir = app.settings.uploads_dir.clone();
    let t0 = std::time::Instant::now();
    let probe = tokio::time::timeout(std::time::Duration::from_secs(2), tokio::task::spawn_blocking(move || std::fs::metadata(&dir).is_ok())).await;
    let probe_ms = t0.elapsed().as_millis() as i64;
    let (some, full) = crate::jobs::io_pressure().unwrap_or((0.0, 0.0));
    let state = if probe.is_err() || full >= 50.0 { "stalled" } else if full >= 20.0 || probe_ms > 300 { "busy" } else { "ok" };
    let (entries, bytes, cap) = crate::ramcache::stats();
    json!({
        "state": state,
        "io_pressure_some_pct": (some * 10.0).round() / 10.0,
        "io_pressure_full_pct": (full * 10.0).round() / 10.0,
        "probe_ms": probe_ms,
        "ram_cache": { "entries": entries, "mb": bytes / 1_048_576, "cap_mb": cap / 1_048_576 },
    })
}

// ---- auth -----------------------------------------------------------------------------------
fn normalize_username(u: &str) -> String {
    cut(&u.trim().to_lowercase(), 40)
}

pub async fn register(req: Req) -> R<Reply> {
    let app = req.app.clone();
    app.rate_check(&format!("register:{}", req.client_ip), 10, 3600).await?;
    let username = normalize_username(&req.js("username").unwrap_or_default());
    let password = req.js("password").unwrap_or_default();
    let email = req.js("email").map(|e| e.trim().to_lowercase()).filter(|e| !e.is_empty()).map(|e| cut(&e, 255));
    let mut display_name = cut(req.js("display_name").unwrap_or_else(|| username.clone()).trim(), 80);
    if display_name.is_empty() {
        display_name = username.clone();
    }
    if username.is_empty() {
        return Err(Reply::err(400, "Username is required."));
    }
    if username.len() < 3 {
        return Err(Reply::err(400, "Username must be at least 3 characters."));
    }
    if !username.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) {
        return Err(Reply::err(400, "Username may only contain letters, numbers, \".\", \"_\", and \"-\"."));
    }
    if password.len() < 8 {
        return Err(Reply::err(400, "Password must be at least 8 characters."));
    }
    if app.db.opt("SELECT id FROM users WHERE LOWER(username)=$1 OR (LOWER(email)=$2 AND email IS NOT NULL)", &[username.as_str().into(), email.clone().into()]).await.is_some() {
        return Err(Reply::err(409, "That username or email is already taken."));
    }
    let hash = auth::password_hash_async(password).await;
    let row = app
        .db
        .one("INSERT INTO users (username, display_name, password_hash, email) VALUES ($1, $2, $3, $4) RETURNING id", &[username.as_str().into(), display_name.into(), hash.into(), email.into()])
        .await;
    let id = match row {
        Ok(Some(r)) if r.i("id").is_some() => r.i("id").unwrap(),
        other => {
            app.telemetry.record("auth", Some("register"), Some("error"), None, Some(json!({ "username": username })));
            let e = other.err().unwrap_or_else(|| "nil".into());
            return Err(Reply::err(500, format!("Registration failed: {e}")));
        }
    };
    app.telemetry.record("auth", Some("register"), Some("success"), None, Some(json!({ "username": username })));
    app.invalidate_user(id);
    let user = app.get_user(id).await.ok_or_else(|| Reply::err(500, "Registration failed: account missing"))?;
    let token = app.issue_session(&user);
    let body = json!({ "user": req.with_user_urls(user), "token": token, "email_verification_sent": false, "email_error": null });
    Ok(app.with_session(Reply::ok(body), &token))
}

pub async fn login(req: Req) -> R<Reply> {
    let app = req.app.clone();
    let username_raw = cut(req.js("username").unwrap_or_default().trim(), 80);
    let password = req.js("password").unwrap_or_default();
    let ip = req.client_ip.clone();
    // Locked out per address only: failures for a username from elsewhere
    // can't lock its owner out. They slow every try for that name instead
    // (up to 4 s), which still makes guessing from many addresses slow.
    let recent = app
        .db
        .opt(
            "SELECT COUNT(*) FILTER (WHERE ip_address=$1) AS by_ip, COUNT(*) FILTER (WHERE username=$2) AS by_name FROM auth_attempts \
             WHERE successful=false AND created_at >= (now() - interval '15 minutes') AND (ip_address=$1 OR username=$2)",
            &[ip.as_str().into(), username_raw.as_str().into()],
        )
        .await;
    if recent.as_ref().and_then(|r| r.i("by_ip")).unwrap_or(0) >= 8 {
        return Err(Reply::err(429, "Too many failed login attempts. Try again later."));
    }
    let by_name = recent.and_then(|r| r.i("by_name")).unwrap_or(0);
    if by_name >= 8 {
        tokio::time::sleep(std::time::Duration::from_millis(((by_name - 7) * 500).min(4000) as u64)).await;
    }
    let username = normalize_username(&username_raw);
    let row = app.db.opt("SELECT id, password_hash FROM users WHERE LOWER(username)=$1", &[username.into()]).await;
    let ok = match &row {
        Some(r) => auth::verify_password_async(password, r.s("password_hash").unwrap_or_default()).await,
        None => false,
    };
    let _ = app
        .db
        .exec(
            "INSERT INTO auth_attempts (username, ip_address, successful) VALUES ($1, $2, $3)",
            &[(!username_raw.is_empty()).then(|| username_raw.clone()).into(), cut(&ip, 64).into(), ok.into()],
        )
        .await;
    app.telemetry.count(if ok { "auth_login_success" } else { "auth_login_failure" }, 1);
    if !ok {
        return Err(Reply::err(401, "Invalid username or password."));
    }
    let id = row.and_then(|r| r.i("id")).unwrap_or(0);
    let _ = app.db.exec("UPDATE users SET last_login_at=now(), last_seen_at=now() WHERE id=$1", &[id.into()]).await;
    app.invalidate_user(id);
    let (user, banned) = app.get_user_ban(id).await.ok_or_else(|| Reply::err(401, "Invalid username or password."))?;
    if banned {
        app.telemetry.count("auth_login_banned", 1);
        return Err(Reply::err(403, user.s("ban_reason").unwrap_or_else(|| "Your account has been suspended.".into())));
    }
    if tobool(user.get("totp_enabled")) {
        return Ok(Reply::ok(json!({ "needs_2fa": true, "pending_token": auth::issue_2fa_pending(app.secret(), id) })));
    }
    let token = app.issue_session(&user);
    Ok(app.with_session(Reply::ok(json!({ "user": req.with_user_urls(user), "token": token })), &token))
}

/// Live TOTP code, else consume a matching recovery code.
pub async fn verify_totp_or_recovery(req: &Req, user_id: i64, code: &str) -> bool {
    let db = &req.app.db;
    let Some(row) = db.opt("SELECT totp_secret, totp_enabled_at, totp_recovery_codes FROM users WHERE id=$1", &[user_id.into()]).await else { return false };
    let (Some(secret), false) = (row.s("totp_secret"), row["totp_enabled_at"].is_null()) else { return false };
    if let Some(step) = crate::totp::matching_step(&secret, code, crate::util::now()) {
        // One use per code: the step must be newer than the last one used.
        // (Before the sync schema there is no column: the update fails and
        // the code is accepted as before.)
        return match db.exec("UPDATE users SET totp_last_step=$2 WHERE id=$1 AND (totp_last_step IS NULL OR totp_last_step < $2)", &[user_id.into(), step.into()]).await {
            Ok(n) => n > 0,
            Err(_) => true,
        };
    }
    let mut codes: Vec<String> = row.s("totp_recovery_codes").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let stripped = code.trim().to_string();
    for i in 0..codes.len() {
        if auth::verify_password_async(stripped.clone(), codes[i].clone()).await {
            codes.remove(i);
            let _ = db.exec("UPDATE users SET totp_recovery_codes=$1 WHERE id=$2", &[json!(codes).to_string().into(), user_id.into()]).await;
            return true;
        }
    }
    false
}

pub async fn verify_2fa(req: Req) -> R<Reply> {
    let app = req.app.clone();
    let code = req.js("code").unwrap_or_default();
    let Some(user_id) = req.js("pending_token").and_then(|t| auth::verify_2fa_pending(app.secret(), &t)) else {
        return Err(Reply::err(401, "Your sign-in attempt expired. Log in again."));
    };
    app.rate_check(&format!("2fa-verify:{user_id}"), 10, 600).await?;
    if !verify_totp_or_recovery(&req, user_id, &code).await {
        return Err(Reply::err(400, "Invalid authentication code."));
    }
    let user = app.get_user(user_id).await.ok_or_else(|| Reply::err(404, "Account not found."))?;
    let token = app.issue_session(&user);
    Ok(app.with_session(Reply::ok(json!({ "user": req.with_user_urls(user), "token": token })), &token))
}

pub async fn logout(req: Req) -> R<Reply> {
    // The device's session ends on the server too, not only its cookie.
    if let (Some(h), Some(id)) = (crate::sync::sessions::current(&req), req.session_id()) {
        crate::sync::sessions::revoke(&req.app, id, &h).await;
    }
    Ok(Reply::ok(json!({ "ok": true })).cookie(req.app.session_cookie("", Some(0))))
}

pub async fn me(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    Ok(Reply::ok(json!({ "user": user_out(&req, user) })))
}

pub async fn update_profile(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let p = crate::user_settings::clean_profile_updates(&req.json).map_err(|e| Reply::err(400, e))?;
    let id = uid(&user);
    let _ = req
        .app
        .db
        .exec(
            "UPDATE users SET display_name=$1, bio=$2, profile_quote=$3, website_url=$4, location_label=$5, profile_headline=$6, featured_tags=$7, profile_color=$8, \
             public_profile=$9, show_liked_count=$10, show_collections=$11, show_recent_uploads=$12, show_friends=$13 WHERE id=$14",
            &[
                p.display_name.into(),
                p.bio.into(),
                p.profile_quote.into(),
                p.website_url.into(),
                p.location_label.into(),
                p.profile_headline.into(),
                p.featured_tags.into(),
                p.profile_color.into(),
                p.public_profile.into(),
                p.show_liked_count.into(),
                p.show_collections.into(),
                p.show_recent_uploads.into(),
                p.show_friends.into(),
                id.into(),
            ],
        )
        .await;
    refreshed(&req, id).await
}

pub async fn update_settings(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let filtered: serde_json::Map<String, Value> = req.json.as_object().map(|o| o.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    let cleaned = crate::user_settings::clean_user_settings(&filtered, &user["user_settings"]).map_err(|e| Reply::err(400, e))?;
    let id = uid(&user);
    // A wallpaper is one of the person's own pictures.
    if let Some(w) = filtered.get("wallpaper_media_id").and_then(|v| crate::util::vint(Some(v))).filter(|w| *w > 0) {
        let mine = req.app.db.opt("SELECT 1 AS x FROM media_items WHERE id=$1 AND user_id=$2 AND media_kind='image' AND deleted_at IS NULL", &[w.into(), id.into()]).await.is_some();
        if !mine {
            return Err(Reply::err(400, "Pick one of your own pictures for the wallpaper."));
        }
    }
    let _ = req.app.db.exec("UPDATE users SET user_settings=$1 WHERE id=$2", &[cleaned.to_string().into(), id.into()]).await;
    refreshed(&req, id).await
}

pub async fn appearance_presets(req: Req) -> R<Reply> {
    req.current_user().await?;
    Ok(Reply::ok(serde_json::from_str(LOOKS).unwrap_or_else(|_| json!({ "gallery": [], "profile": [] }))))
}

pub async fn update_avatar(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    let Some(f) = req.file("file").filter(|f| !f.data.is_empty()) else { return Err(Reply::err(400, "Upload is empty.")) };
    if f.data.len() > 5 * 1024 * 1024 {
        return Err(Reply::err(413, "Avatars must be 5MB or smaller."));
    }
    req.app.rate_check(&format!("avatar:{id}"), 20, 3600).await?;
    let Some((mime, "image")) = crate::sniff::sniff_magic(&f.data) else { return Err(Reply::err(400, "Avatar must be an image.")) };
    let name = crate::sniff::clean_filename(&f.filename, "avatar");
    if crate::sniff::safe_extension(&name, mime).is_none() {
        return Err(Reply::err(400, "Unsupported file extension."));
    }
    let sha = crate::media_files::sha256_bytes(&f.data);
    crate::media_files::save_avatar_file(&req.app.db, id, &f.data, &sha, mime, &name).await.map_err(|e| Reply::err(500, format!("Avatar upload failed: {e}")))?;
    refreshed(&req, id).await
}

pub async fn verify_age(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    if !tobool(req.json.get("confirm_over_18")) {
        return Err(Reply::err(400, "Confirm that you are 18 or older to continue."));
    }
    if crate::agecheck::flagged_minor(&req.app, uid(&user)).await {
        return Err(Reply::err(403, "An age check from your Apple Account says this account is under 18, so 18+ posts stay hidden. If that's wrong, ask an admin."));
    }
    let b = req.js("birthdate").unwrap_or_default();
    let shape_ok = b.len() == 10 && b.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
    if !shape_ok {
        return Err(Reply::err(400, "Birthdate must use YYYY-MM-DD."));
    }
    let Ok(Some(row)) = req.app.db.one("SELECT ($1::text::date > CURRENT_DATE) AS in_future, date_part('year', age(CURRENT_DATE, $1::text::date)) AS age_years", &[P::Text(b.clone())]).await else {
        return Err(Reply::err(400, "Invalid birthdate."));
    };
    if tobool(row.get("in_future")) {
        return Err(Reply::err(400, "Birthdate cannot be in the future."));
    }
    if row.i("age_years").unwrap_or(0) < 18 {
        return Err(Reply::err(403, "You must be 18 or older to view 18+ posts."));
    }
    let id = uid(&user);
    let _ = req.app.db.exec("UPDATE users SET birthdate=$1::text::date, age_verified_at=now(), adult_content_consent=true WHERE id=$2", &[P::Text(b), id.into()]).await;
    refreshed(&req, id).await
}

/// The iPhone app's Apple age range answer (see `crate::agecheck`).
/// Body: `lower_bound`, `upper_bound` (Apple's, either may be null),
/// `declaration` (how Apple knows: selfDeclared, guardianDeclared,
/// confirmed, ...), `parental_controls` (any active).
pub async fn verify_age_apple(req: Req) -> R<Reply> {
    use crate::agecheck::{Decision, clean_declaration, decide, record};
    let user = req.current_user().await?;
    let id = uid(&user);
    req.app.rate_check(&format!("agecheck:{id}"), 10, 3600).await?;
    let bound = |k: &str| req.json.get(k).and_then(Value::as_i64);
    let (lower, upper) = (bound("lower_bound"), bound("upper_bound"));
    let declaration = clean_declaration(&req.js("declaration").unwrap_or_default());
    let decision = decide(lower, upper, tobool(req.json.get("parental_controls")));
    match decision {
        Decision::Adult => {
            if crate::agecheck::flagged_minor(&req.app, id).await {
                return Err(Reply::err(403, "An earlier age check said this account is under 18. If that's wrong, ask an admin."));
            }
            record(&req.app, id, &declaration, lower, upper, false).await;
            let _ = req.app.db.exec("UPDATE users SET age_verified_at=now(), adult_content_consent=true WHERE id=$1", &[id.into()]).await;
            refreshed(&req, id).await
        }
        Decision::Minor => {
            record(&req.app, id, &declaration, lower, upper, true).await;
            let _ = req.app.db.exec("UPDATE users SET age_verified_at=NULL, adult_content_consent=false WHERE id=$1", &[id.into()]).await;
            req.app.invalidate_user(id);
            Err(Reply::err(403, "Your Apple Account says you're under 18, so 18+ posts stay hidden."))
        }
        Decision::Unclear => Err(Reply::err(400, "Apple couldn't confirm you're 18 or older. You can use your birthdate instead.")),
    }
}

pub async fn change_password(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let old = req.js("old_password").unwrap_or_default();
    let new = req.js("new_password").unwrap_or_default();
    if new.len() < 8 {
        return Err(Reply::err(400, "New password must be at least 8 characters."));
    }
    if new.len() > 1024 {
        return Err(Reply::err(400, "New password is too long."));
    }
    let id = uid(&user);
    req.app.rate_check(&format!("password-check:{id}"), 10, 900).await?;
    let stored = req.app.db.opt("SELECT password_hash FROM users WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("password_hash"));
    let ok = match stored {
        Some(h) => auth::verify_password_async(old, h).await,
        None => false,
    };
    if !ok {
        return Err(Reply::err(401, "Current password is incorrect."));
    }
    let h = auth::password_hash_async(new).await;
    let _ = req.app.db.exec("UPDATE users SET password_hash=$1 WHERE id=$2", &[h.into(), id.into()]).await;
    // A new password signs every other device out (this one gets a new token).
    Ok(crate::sync::sessions::keep_only_this(&req, id, json!({ "ok": true })).await)
}

pub async fn export_account(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    let db = &req.app.db;
    let q = |sql: &'static str| async move { db.all(sql, &[id.into()]).await };
    let payload = json!({
        "exported_at": iso_now(),
        "profile": req.app.get_user(id).await,
        "media": q("SELECT id, title, description, tags, media_kind, visibility, views, downloads, created_at FROM media_items WHERE user_id=$1 ORDER BY created_at DESC").await,
        "collections": q("SELECT id, name, description, is_public, is_smart, created_at FROM media_collections WHERE user_id=$1 ORDER BY created_at DESC").await,
        "following": q("SELECT u.id, u.username FROM user_follows f JOIN users u ON u.id = f.followed_id WHERE f.follower_id=$1").await,
        "followers": q("SELECT u.id, u.username FROM user_follows f JOIN users u ON u.id = f.follower_id WHERE f.followed_id=$1").await,
        "likes": q("SELECT media_id FROM media_likes WHERE user_id=$1").await,
        "bookmarks": q("SELECT media_id FROM media_bookmarks WHERE user_id=$1").await,
        "comments": q("SELECT media_id, body, created_at FROM media_comments WHERE user_id=$1 ORDER BY created_at DESC").await,
        "saved_searches": q("SELECT name, filter_json, created_at FROM saved_searches WHERE user_id=$1 ORDER BY created_at DESC").await,
    });
    Ok(Reply::text(200, payload.to_string(), "application/json; charset=utf-8").header("Content-Disposition", format!("attachment; filename=\"image-gallery-export-{id}.json\"")))
}

// ---- Discord verification ----------------------------------------------------------------------
pub async fn discord_verify_status(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let pending = req.app.db.opt("SELECT method, expires_at, (now() > expires_at) AS is_expired FROM discord_verifications WHERE user_id=$1", &[uid(&user).into()]).await;
    let pending = pending.filter(|p| !tobool(p.get("is_expired"))).map(|p| json!({ "method": p["method"], "expires_at": p["expires_at"] }));
    Ok(Reply::ok(json!({
        "verified": !user["discord_verified_at"].is_null(),
        "discord_username": user["discord_username"],
        "discord_user_id": user["discord_user_id"],
        "pending": pending,
        "dm_available": crate::discord::bot_enabled(&req.app),
    })))
}

pub async fn discord_verify_start(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    req.app.rate_check(&format!("discord_verify:{id}"), 5, 3600).await?;
    let method = req.js("method").unwrap_or_default();
    if method != "dm" && method != "webhook" {
        return Err(Reply::err(400, "method must be \"dm\" or \"webhook\"."));
    }
    let code = auth::verification_code();
    let target = if method == "dm" {
        if !crate::discord::bot_enabled(&req.app) {
            return Err(Reply::err(400, "Discord verification isn't configured on this server yet."));
        }
        let t = req.js("discord_user_id").unwrap_or_default();
        if t.is_empty() || !t.chars().all(|c| c.is_ascii_digit()) {
            return Err(Reply::err(
                400,
                "Enter a valid Discord User ID (numbers only -- in Discord, enable Settings > Advanced > Developer Mode, then right-click your name and Copy User ID).",
            ));
        }
        crate::discord::send_dm(&req.app, &t, &format!("Your Nyxframe verification code is: {code}\nIt expires in 10 minutes.")).await.map_err(|e| Reply::err(400, e))?;
        t
    } else {
        let url = user["user_settings"].get("discord_webhook_url").and_then(Value::as_str).unwrap_or("").to_string();
        if !crate::discord::webhook_valid(&url) {
            return Err(Reply::err(400, "Set a Discord webhook URL under Settings > Integrations first."));
        }
        crate::discord::webhook_send(
            &req.app,
            &url,
            json!([{ "title": "Nyxframe verification code", "description": format!("Code: **{code}**\nExpires in 10 minutes. Enter it on the Settings page."), "color": 0x37c9a7 }]),
        );
        url
    };
    let _ = req
        .app
        .db
        .exec(
            "INSERT INTO discord_verifications (user_id, code_hash, method, target, attempts, expires_at) VALUES ($1, $2, $3, $4, 0, now() + interval '10 minutes') \
             ON CONFLICT (user_id) DO UPDATE SET code_hash=EXCLUDED.code_hash, method=EXCLUDED.method, target=EXCLUDED.target, attempts=0, expires_at=EXCLUDED.expires_at, created_at=now()",
            &[id.into(), auth::sha256_hex(&code).into(), method.as_str().into(), cut(&target, 255).into()],
        )
        .await;
    Ok(Reply::ok(json!({ "ok": true, "method": method, "expires_in_seconds": 600 })))
}

pub async fn discord_verify_confirm(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    let code = req.js("code").unwrap_or_default().trim().to_string();
    if code.is_empty() {
        return Err(Reply::err(400, "Enter the code you received."));
    }
    let db = &req.app.db;
    let Some(p) = db.opt("SELECT method, target, code_hash, attempts, (now() > expires_at) AS is_expired FROM discord_verifications WHERE user_id=$1", &[id.into()]).await else {
        return Err(Reply::err(400, "No verification in progress -- start over."));
    };
    if p.i("attempts").unwrap_or(0) >= 5 || tobool(p.get("is_expired")) {
        let _ = db.exec("DELETE FROM discord_verifications WHERE user_id=$1", &[id.into()]).await;
        return Err(Reply::err(400, "That code expired or had too many incorrect attempts -- start over."));
    }
    if Some(auth::sha256_hex(&code)) != p.s("code_hash").map(|h| h.trim().to_string()) {
        let _ = db.exec("UPDATE discord_verifications SET attempts=attempts+1 WHERE user_id=$1", &[id.into()]).await;
        return Err(Reply::err(400, "Incorrect code."));
    }
    if p.s("method").as_deref() == Some("dm") {
        let target = p.s("target").unwrap_or_default();
        let name = crate::discord::get_user(&req.app, &target).await;
        let _ = db.exec("UPDATE users SET discord_user_id=$1, discord_username=$2, discord_verified_at=now() WHERE id=$3", &[target.into(), name.into(), id.into()]).await;
    } else {
        let _ = db.exec("UPDATE users SET discord_verified_at=now() WHERE id=$1", &[id.into()]).await;
    }
    let _ = db.exec("DELETE FROM discord_verifications WHERE user_id=$1", &[id.into()]).await;
    refreshed(&req, id).await
}

pub async fn discord_unlink(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    let _ = req.app.db.exec("UPDATE users SET discord_user_id=NULL, discord_username=NULL, discord_verified_at=NULL WHERE id=$1", &[id.into()]).await;
    let _ = req.app.db.exec("DELETE FROM discord_verifications WHERE user_id=$1", &[id.into()]).await;
    refreshed(&req, id).await
}

// ---- TOTP ----------------------------------------------------------------------------------------
fn recovery_count(row: &Option<Value>) -> usize {
    row.as_ref().and_then(|r| r.s("totp_recovery_codes")).and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()).map(|v| v.len()).unwrap_or(0)
}

pub async fn totp_status(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = req.app.db.opt("SELECT totp_enabled_at, totp_recovery_codes FROM users WHERE id=$1", &[uid(&user).into()]).await;
    let enabled = row.as_ref().is_some_and(|r| !r["totp_enabled_at"].is_null());
    Ok(Reply::ok(json!({ "enabled": enabled, "recovery_codes_remaining": recovery_count(&row) })))
}

pub async fn totp_enroll(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    // Starting over would switch working 2FA off without the password:
    // turning it off (password checked) comes first.
    if tobool(user.get("totp_enabled")) {
        return Err(Reply::err(409, "Two-factor sign-in is already on. Turn it off first to set it up again."));
    }
    req.app.rate_check(&format!("2fa-enroll:{}", uid(&user)), 10, 3600).await?;
    let secret = crate::totp::generate_secret();
    let _ = req.app.db.exec("UPDATE users SET totp_secret=$1, totp_enabled_at=NULL WHERE id=$2", &[secret.as_str().into(), uid(&user).into()]).await;
    let uri = crate::totp::provisioning_uri(&secret, &user.s("username").unwrap_or_default(), "Nyxframe");
    Ok(Reply::ok(json!({ "secret": secret, "uri": uri })))
}

pub async fn totp_confirm(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    req.app.rate_check(&format!("2fa-confirm:{id}"), 10, 600).await?;
    let code = req.js("code").unwrap_or_default();
    let Some(secret) = req.app.db.opt("SELECT totp_secret FROM users WHERE id=$1 AND totp_enabled_at IS NULL", &[id.into()]).await.and_then(|r| r.s("totp_secret")) else {
        return Err(Reply::err(400, "Start 2FA setup first."));
    };
    if !crate::totp::verify_code(&secret, &code, crate::util::now()) {
        return Err(Reply::err(400, "Incorrect code. Check your authenticator app and try again."));
    }
    let codes = crate::totp::recovery_codes(8);
    let mut hashed = Vec::with_capacity(codes.len());
    for c in &codes {
        hashed.push(auth::password_hash_async(c.clone()).await);
    }
    let _ = req.app.db.exec("UPDATE users SET totp_enabled_at=now(), totp_recovery_codes=$1 WHERE id=$2", &[json!(hashed).to_string().into(), id.into()]).await;
    req.app.invalidate_user(id);
    Ok(crate::sync::sessions::keep_only_this(&req, uid(&user), json!({ "enabled": true, "recovery_codes": codes })).await)
}

pub async fn totp_disable(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    req.app.rate_check(&format!("password-check:{id}"), 10, 900).await?;
    let password = req.js("password").unwrap_or_default();
    let stored = req.app.db.opt("SELECT password_hash FROM users WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("password_hash"));
    let ok = match stored {
        Some(h) => auth::verify_password_async(password, h).await,
        None => false,
    };
    if !ok {
        return Err(Reply::err(400, "Incorrect password."));
    }
    let _ = req.app.db.exec("UPDATE users SET totp_secret=NULL, totp_enabled_at=NULL, totp_recovery_codes=NULL WHERE id=$1", &[id.into()]).await;
    req.app.invalidate_user(id);
    Ok(crate::sync::sessions::keep_only_this(&req, uid(&user), json!({ "enabled": false })).await)
}

// ---- API keys --------------------------------------------------------------------------------------
pub async fn create_api_key(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let label = cut(req.js("label").unwrap_or_else(|| "API key".into()).trim(), 80);
    let raw = format!("{}{}", app::api_key_prefix(), auth::random_hex(24));
    let row = req
        .app
        .db
        .one("INSERT INTO api_keys (user_id, label, token_hash) VALUES ($1, $2, $3) RETURNING id, created_at", &[uid(&user).into(), label.as_str().into(), auth::sha256_hex(&raw).into()])
        .await
        .map_err(|e| Reply::err(500, format!("Could not create API key: {e}")))?
        .ok_or_else(|| Reply::err(500, "Could not create API key: nil"))?;
    Ok(Reply::ok(json!({ "key": raw, "id": row["id"], "label": label, "created_at": row["created_at"] })))
}

pub async fn list_api_keys(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let rows = req.app.db.all("SELECT id, label, created_at, last_used_at, revoked_at FROM api_keys WHERE user_id=$1 ORDER BY created_at DESC", &[uid(&user).into()]).await;
    Ok(Reply::ok(json!({ "api_keys": rows })))
}

pub async fn revoke_api_key(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let Some(kid) = req.pi("key_id") else { return Err(Reply::err(404, "API key not found.")) };
    let _ = req.app.db.exec("UPDATE api_keys SET revoked_at=now() WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL", &[kid.into(), uid(&user).into()]).await;
    Ok(Reply::ok(json!({ "ok": true })))
}
