//! Reports, part 2: a report can point at a moment of a video, and the
//! person who reported hears the outcome (in plain words, without naming
//! anyone) once the owner of the site decides.

use crate::db::J;

pub fn outcome_text(status: &str, removed: bool) -> &'static str {
    match (status, removed) {
        (_, true) => "Thanks for your report: the post was removed.",
        ("reviewed", false) => "Thanks for your report: we looked at it and took action where needed.",
        _ => "Thanks for your report: we looked at it and it doesn't break the rules.",
    }
}

/// Called by the admin resolve handler.
pub async fn resolved(app: &crate::app::App, report_id: i64, status: &str, removed: bool) {
    if !super::ready() {
        return;
    }
    let text = outcome_text(status, removed);
    let Some(r) = app
        .db
        .opt("UPDATE media_reports SET outcome=$2, resolved_at=now() WHERE id=$1 AND resolved_at IS NULL RETURNING user_id, media_id", &[report_id.into(), text.into()])
        .await
    else {
        return;
    };
    if let Some(u) = r.i("user_id") {
        crate::routes::notify::create(app, u, None, "report_outcome", if removed { None } else { r.i("media_id") }, Some(text)).await;
    }
}

/// Saves the moment on a new report (`at_seconds`), when given.
pub async fn add_moment(app: &crate::app::App, report_id: i64, at: Option<f64>) {
    if let (Some(t), true) = (at.filter(|t| t.is_finite() && *t >= 0.0 && *t < 86_400.0), super::ready()) {
        let _ = app.db.exec("UPDATE media_reports SET at_seconds=$2 WHERE id=$1", &[report_id.into(), t.into()]).await;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn outcomes() {
        assert!(super::outcome_text("dismissed", false).contains("doesn't break"));
        assert!(super::outcome_text("reviewed", true).contains("removed"));
    }
}
