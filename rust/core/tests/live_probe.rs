//! Live check of the app's playback path (set NYX_LIVE_USER/NYX_LIVE_PASS).
use nyxframe_core::{NyxCore, PlatformStore};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

struct Mem(Mutex<Option<String>>);
impl PlatformStore for Mem {
    fn load_token(&self) -> Option<String> { self.0.lock().unwrap().clone() }
    fn save_token(&self, t: Option<String>) { *self.0.lock().unwrap() = t; }
    fn load_value(&self, _: String) -> Option<String> {
        None
    }
    fn save_value(&self, _: String, _: Option<String>) {}
}

#[test]
fn probe_live() {
    let (Ok(user), Ok(pass)) = (std::env::var("NYX_LIVE_USER"), std::env::var("NYX_LIVE_PASS")) else { return };
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let core = NyxCore::new("https://gallery.xenusanimations.studio".into(), Arc::new(Mem(Mutex::new(None))));
        let body = serde_json::json!({ "username": user, "password": pass }).to_string().into_bytes();
        let login = core.request("POST".into(), "/api/auth/login".into(), HashMap::new(), Some(body)).await.expect("login");
        let v: serde_json::Value = serde_json::from_slice(&login).unwrap();
        core.set_token(v["token"].as_str().map(str::to_string));
        let d = core.request("GET".into(), "/api/media/4380".into(), HashMap::new(), None).await.unwrap();
        let d: serde_json::Value = serde_json::from_slice(&d).unwrap();
        let file = d["media"]["url"].as_str().unwrap().to_string();
        let base = file.trim_end_matches(|c| c != '?').trim_end_matches('?').trim_end_matches("/file").to_string();
        let qs = file.split_once('?').map(|(_, q)| format!("?{q}")).unwrap_or_default();
        for q in ["1080p", "original"] {
            let url = format!("{base}/hls/{q}/playlist.m3u8{qs}");
            let t = std::time::Instant::now();
            let p = core.probe_url(url.clone()).await;
            println!("{q}: {:?} in {:?}", p.as_ref().map(|r| (r.status, r.retry_after, r.final_url.replace(&base, ""))), t.elapsed());
        }
        let plan = core.playback_plan(4380, qs.trim_start_matches('?').to_string()).await;
        println!("plan: {:?}", plan);
    });
}
