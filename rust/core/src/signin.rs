//! Passkey sign-in for the apps (2026-11-30). A sideloaded app can't carry
//! the Associated Domains entitlement in-app passkeys need, so the app opens
//! the site's `/app-auth` page in Apple's sign-in sheet
//! (ASWebAuthenticationSession), where Safari's passkeys (iCloud Keychain)
//! work: sign in with a passkey, or a password and then make one
//! (`create_passkey`). The page redirects to `nyxframe://auth?code=..&state=..`;
//! `app_signin_finish` checks the state and trades the code + the PKCE
//! verifier for a session. Server side: rust/server/src/passkeys.rs.

use crate::{CoreError, on_rt};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Mutex;

pub const CALLBACK_SCHEME: &str = "nyxframe";
const CALLBACK: &str = "nyxframe://auth";

/// (state, PKCE verifier) of the sign-in in progress.
static PENDING: Mutex<Option<(String, String)>> = Mutex::new(None);

#[derive(uniffi::Record, Clone, Debug)]
pub struct AppSignIn {
    /// Open this in ASWebAuthenticationSession...
    pub url: String,
    /// ...with this callbackURLScheme.
    pub callback_scheme: String,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct AppSignInResult {
    pub token: String,
    /// The account, as /api/auth/login returns it (decode with the app's user model).
    pub user_json: String,
}

fn random_b64(n: usize) -> String {
    let v: Vec<u8> = (0..n).map(|_| rand::random::<u8>()).collect();
    URL_SAFE_NO_PAD.encode(v)
}

pub(crate) fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// `nyxframe://auth?code=..&state=..` -> (code, state)
pub(crate) fn parse_callback(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix(CALLBACK)?.strip_prefix('?')?;
    let (mut code, mut state) = (None, None);
    for pair in rest.split('&') {
        let (k, v) = pair.split_once('=')?;
        let v = urlencoding::decode(v).ok()?.into_owned();
        match k {
            "code" => code = Some(v),
            "state" => state = Some(v),
            _ => {}
        }
    }
    Some((code?, state?))
}

/// Starts a browser sign-in; `create_passkey` asks the page to make a passkey
/// once signed in ("Set up a passkey" in the app).
#[uniffi::export]
pub fn app_signin_start(base_url: String, create_passkey: bool) -> AppSignIn {
    let state = random_b64(16);
    let verifier = random_b64(48);
    let mut url = format!(
        "{}/app-auth?state={}&challenge={}&redirect={}",
        base_url.trim_end_matches('/'),
        urlencoding::encode(&state),
        urlencoding::encode(&pkce_challenge(&verifier)),
        urlencoding::encode(CALLBACK)
    );
    if create_passkey {
        url.push_str("&mode=create");
    }
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((state, verifier));
    AppSignIn { url, callback_scheme: CALLBACK_SCHEME.into() }
}

/// Finishes it with the URL ASWebAuthenticationSession returned.
#[uniffi::export]
pub async fn app_signin_finish(base_url: String, callback_url: String) -> Result<AppSignInResult, CoreError> {
    on_rt(async move {
        let (code, state) = parse_callback(&callback_url).ok_or_else(|| CoreError::Decoding { message: "The sign-in page returned an unexpected link.".into() })?;
        let pending = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some((_, verifier)) = pending.filter(|(s, _)| *s == state) else {
            return Err(CoreError::Server { status_code: 400, message: "This sign-in was started elsewhere. Try again.".into() });
        };
        let url = format!("{}/api/auth/app-code", base_url.trim_end_matches('/'));
        let resp = reqwest::Client::new()
            .post(url)
            .json(&json!({ "code": code, "code_verifier": verifier }))
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| CoreError::Network { message: e.to_string() })?;
        let status = resp.status().as_u16();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        if !(200..300).contains(&status) {
            let message = v.get("detail").or(v.get("error")).and_then(Value::as_str).unwrap_or("Sign-in failed.").to_string();
            return Err(CoreError::Server { status_code: status, message });
        }
        let token = v.get("token").and_then(Value::as_str).filter(|t| !t.is_empty()).ok_or_else(|| CoreError::Decoding { message: "The server didn't return a session.".into() })?;
        Ok(AppSignInResult { token: token.to_string(), user_json: v.get("user").cloned().unwrap_or(Value::Null).to_string() })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pkce_matches_rfc7636() {
        assert_eq!(pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }
    #[test]
    fn callback_parses_and_start_builds_the_url() {
        assert_eq!(parse_callback("nyxframe://auth?code=a%2Bb&state=xyz"), Some(("a+b".into(), "xyz".into())));
        assert_eq!(parse_callback("https://evil/auth?code=a&state=b"), None);
        let s = app_signin_start("https://gallery.example/".into(), true);
        assert!(s.url.starts_with("https://gallery.example/app-auth?state="));
        assert!(s.url.ends_with("&mode=create"));
        assert_eq!(s.callback_scheme, "nyxframe");
    }
}
