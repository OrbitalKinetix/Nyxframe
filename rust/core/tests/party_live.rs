//! Live check of the watch-party client against a running server.
//! Runs only with NYX_LIVE_URL set (e.g. http://127.0.0.1:8788) and a
//! public video id in NYX_LIVE_VIDEO.

use nyxframe_core::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct NoStore;
impl PlatformStore for NoStore {
    fn load_token(&self) -> Option<String> {
        None
    }
    fn save_token(&self, _token: Option<String>) {}
    fn load_value(&self, _: String) -> Option<String> {
        None
    }
    fn save_value(&self, _: String, _: Option<String>) {}
}

#[derive(Default)]
struct Log(Mutex<Vec<String>>);
impl PartyListener for Log {
    fn joined(&self, member_id: i64, host: bool, media_id: i64, _anyone: bool) {
        self.0.lock().unwrap().push(format!("joined {member_id} host={host} media={media_id}"));
    }
    fn state_changed(&self) {
        self.0.lock().unwrap().push("state".into());
    }
    fn members(&self, members: Vec<PartyMember>) {
        self.0.lock().unwrap().push(format!("members {}", members.len()));
    }
    fn message(&self, m: PartyMessage) {
        self.0.lock().unwrap().push(format!("chat {}: {}", m.name, m.text));
    }
    fn reaction(&self, emoji: String, _name: String) {
        self.0.lock().unwrap().push(format!("react {emoji}"));
    }
    fn settings(&self, on: bool) {
        self.0.lock().unwrap().push(format!("settings {on}"));
    }
    fn status(&self, t: String) {
        self.0.lock().unwrap().push(format!("status {t}"));
    }
    fn ended(&self) {
        self.0.lock().unwrap().push("ended".into());
    }
}

fn has(l: &Log, s: &str) -> bool {
    l.0.lock().unwrap().iter().any(|x| x.starts_with(s))
}

#[tokio::test(flavor = "multi_thread")]
async fn party_round_trip() {
    let (Ok(url), Ok(video)) = (std::env::var("NYX_LIVE_URL"), std::env::var("NYX_LIVE_VIDEO")) else { return };
    let video: i64 = video.parse().unwrap();
    let core = NyxCore::new(url, Arc::new(NoStore));
    let t = core.party_create(video, 10.0).await.expect("create");
    assert_eq!(core.party_media(t.code.clone()).await.unwrap(), video);
    let hl = Arc::new(Log::default());
    let gl = Arc::new(Log::default());
    let host = core.party_join(t.code.clone(), "Host".into(), t.host_key.clone(), hl.clone());
    let guest = core.party_join(t.code.clone(), "Guest test".into(), String::new(), gl.clone());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(host.is_host() && host.can_control());
    assert!(!guest.is_host() && !guest.can_control());
    assert!(has(&gl, "joined") && has(&hl, "joined"));
    host.push_state(true, 40.0, 1.0).await.expect("push");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(has(&gl, "state"), "{:?}", gl.0.lock().unwrap());
    // Guest far behind and paused: the room plays from ~40 s.
    match guest.correct(0.0, false, 300.0) {
        PartyCorrection::Seek { to } => assert!((39.0..45.0).contains(&to), "{to}"),
        c => panic!("{c:?}"),
    }
    match guest.correct(40.5, false, 300.0) {
        PartyCorrection::Play => {}
        c => panic!("{c:?}"),
    }
    assert!(guest.push_state(false, 1.0, 1.0).await.is_err(), "guests can't control by default");
    guest.send_message("hello from the core".into()).await.expect("chat");
    guest.react("🔥".into()).await.ok();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(has(&hl, "chat Guest test: hello from the core"), "{:?}", hl.0.lock().unwrap());
    host.set_anyone_controls(true).await.expect("settings");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(guest.can_control());
    host.end_party().await.expect("end");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(has(&gl, "ended"), "{:?}", gl.0.lock().unwrap());
}
