//! 18+ age verification for the apps (2026-12-16): Apple's Declared Age
//! Range answer (iOS 26+) and the birthdate form, both returning the
//! refreshed account as JSON (decode with the app's user model). Swift only
//! asks Apple and draws the sheet. Server: rust/server/src/agecheck.rs.

use crate::{CoreError, NyxCore, on_rt};
use serde_json::{Value, json};
use std::collections::HashMap;

/// What Apple's `requestAgeRange(ageGates: 18)` answered.
#[derive(uniffi::Record, Clone, Debug)]
pub struct AppleAgeRange {
    pub lower_bound: Option<i32>,
    pub upper_bound: Option<i32>,
    /// `String(describing:)` of Apple's AgeRangeDeclaration (selfDeclared, guardianDeclared, confirmed, ...); "" when none.
    pub declaration: String,
    /// Any parental controls active on the account.
    pub parental_controls: bool,
}

pub(crate) fn apple_body(r: &AppleAgeRange) -> Value {
    json!({
        "lower_bound": r.lower_bound,
        "upper_bound": r.upper_bound,
        "declaration": r.declaration.trim(),
        "parental_controls": r.parental_controls,
    })
}

/// YYYY-MM-DD, or None for a date that doesn't exist.
pub(crate) fn birthdate_text(year: i32, month: u32, day: u32) -> Option<String> {
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    ((1900..=9999).contains(&year) && (1..=days).contains(&day)).then(|| format!("{year:04}-{month:02}-{day:02}"))
}

async fn post_user(i: std::sync::Arc<crate::Inner>, path: &str, body: Value) -> Result<String, CoreError> {
    let b = i.exchange_json("POST", path, &HashMap::new(), Some(body.to_string().into_bytes())).await?;
    let v: Value = serde_json::from_slice(&b).map_err(|e| CoreError::Decoding { message: e.to_string() })?;
    let user = v.get("user").filter(|u| u.is_object()).ok_or_else(|| CoreError::Decoding { message: "The server didn't return the account.".into() })?;
    Ok(user.to_string())
}

#[uniffi::export]
impl NyxCore {
    /// Sends Apple's age range; returns the account JSON when it shows 18+.
    /// Under 18 comes back as a 403 (and the account is remembered as under 18).
    pub async fn verify_age_apple(&self, range: AppleAgeRange) -> Result<String, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { post_user(i, "/api/me/age-verification/apple", apple_body(&range)).await }).await
    }

    /// The birthdate form (the person also ticked "I am 18 or older").
    pub async fn verify_age_birthdate(&self, year: i32, month: u32, day: u32) -> Result<String, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let b = birthdate_text(year, month, day).ok_or_else(|| CoreError::Server { status_code: 400, message: "That date doesn't exist.".into() })?;
            post_user(i, "/api/me/age-verification", json!({ "birthdate": b, "confirm_over_18": true })).await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_answer_becomes_the_request_body() {
        let r = AppleAgeRange { lower_bound: Some(18), upper_bound: None, declaration: " confirmed ".into(), parental_controls: false };
        assert_eq!(apple_body(&r), json!({ "lower_bound": 18, "upper_bound": null, "declaration": "confirmed", "parental_controls": false }));
    }

    #[test]
    fn birthdates_are_real_days() {
        assert_eq!(birthdate_text(2002, 3, 7).as_deref(), Some("2002-03-07"));
        assert_eq!(birthdate_text(2000, 2, 29).as_deref(), Some("2000-02-29"));
        assert_eq!(birthdate_text(1900, 2, 29), None);
        assert_eq!(birthdate_text(2001, 4, 31), None);
        assert_eq!(birthdate_text(2001, 13, 1), None);
    }
}
