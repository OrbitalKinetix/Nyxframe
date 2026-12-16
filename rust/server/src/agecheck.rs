//! Age checks beyond a typed birthdate (2026-12-16).
//!
//! Apple's Declared Age Range (iOS 26+): the iPhone app asks Apple for the
//! person's age range against an 18 gate and posts what Apple answered
//! (`POST /api/me/age-verification/apple`). Apple gives no signed token, so
//! the server takes the app's word for it, like the birthdate form. What it
//! adds: Apple's answer comes from the Apple Account (set by a parent for
//! Family Sharing children, or confirmed by card/ID), and an "under 18"
//! answer is remembered (`minor_at`), after which the typed birthdate form
//! refuses that account. Only an admin clearing the row lifts it.
//!
//! Table `nyx_age_checks`, one row per account, made on first use.

use crate::app::App;
use crate::db::P;
use tokio::sync::OnceCell;

static TABLES: OnceCell<()> = OnceCell::const_new();

pub async fn tables(app: &App) {
    TABLES
        .get_or_init(|| async {
            let _ = app
                .db
                .batch(
                    "CREATE TABLE IF NOT EXISTS nyx_age_checks (user_id BIGINT PRIMARY KEY, method TEXT NOT NULL, declaration TEXT, \
                     lower_bound INT, upper_bound INT, minor_at TIMESTAMPTZ, checked_at TIMESTAMPTZ NOT NULL DEFAULT now());",
                )
                .await;
        })
        .await;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Adult,
    Minor,
    /// Apple's range doesn't settle 18+ (no bounds, or parental controls on an adult range).
    Unclear,
}

/// What Apple's answer means for 18+ posts. `lower`/`upper` are Apple's
/// bounds (an 18 gate gives lower 18 for adults, upper 17 under it).
pub fn decide(lower: Option<i64>, upper: Option<i64>, parental_controls: bool) -> Decision {
    if upper.is_some_and(|u| u < 18) {
        return Decision::Minor;
    }
    if lower.is_some_and(|l| l >= 18) && !parental_controls {
        return Decision::Adult;
    }
    Decision::Unclear
}

/// Apple's declaration name, kept to letters (it's stored and shown in Admin).
pub fn clean_declaration(d: &str) -> String {
    let s: String = d.chars().filter(char::is_ascii_alphanumeric).take(40).collect();
    if s.is_empty() { "unknown".into() } else { s }
}

/// True when an age check said this account is under 18.
pub async fn flagged_minor(app: &App, user_id: i64) -> bool {
    tables(app).await;
    app.db
        .opt("SELECT (minor_at IS NOT NULL) AS minor FROM nyx_age_checks WHERE user_id=$1", &[user_id.into()])
        .await
        .is_some_and(|r| crate::util::tobool(r.get("minor")))
}

pub async fn record(app: &App, user_id: i64, declaration: &str, lower: Option<i64>, upper: Option<i64>, minor: bool) {
    tables(app).await;
    let bound = |v: Option<i64>| v.map(|v| P::Int(v.clamp(0, 200))).unwrap_or(P::Null);
    let _ = app
        .db
        .exec(
            "INSERT INTO nyx_age_checks (user_id, method, declaration, lower_bound, upper_bound, minor_at, checked_at) \
             VALUES ($1, 'apple', $2, $3::bigint::int, $4::bigint::int, CASE WHEN $5 THEN now() END, now()) \
             ON CONFLICT (user_id) DO UPDATE SET method='apple', declaration=EXCLUDED.declaration, lower_bound=EXCLUDED.lower_bound, \
             upper_bound=EXCLUDED.upper_bound, minor_at=COALESCE(nyx_age_checks.minor_at, EXCLUDED.minor_at), checked_at=now()",
            &[user_id.into(), P::Text(declaration.to_string()), bound(lower), bound(upper), minor.into()],
        )
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_ranges_decide_18_plus() {
        assert_eq!(decide(Some(18), None, false), Decision::Adult);
        assert_eq!(decide(Some(21), Some(25), false), Decision::Adult);
        assert_eq!(decide(None, Some(17), false), Decision::Minor);
        assert_eq!(decide(Some(13), Some(17), false), Decision::Minor);
        assert_eq!(decide(Some(13), Some(17), true), Decision::Minor);
        assert_eq!(decide(Some(18), None, true), Decision::Unclear);
        assert_eq!(decide(None, None, false), Decision::Unclear);
    }

    #[test]
    fn declarations_are_kept_to_letters() {
        assert_eq!(clean_declaration("selfDeclared"), "selfDeclared");
        assert_eq!(clean_declaration("x'; DROP--"), "xDROP");
        assert_eq!(clean_declaration(""), "unknown");
    }
}
