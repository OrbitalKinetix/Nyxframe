//! Streams an HLS master playlist into a `<video>` through Media Source:
//! the engine (`engine.rs`) decides what to fetch; this does the fetching
//! (with retries, 503 + Retry-After for renditions still encoding) and the
//! SourceBuffer appends, trimming and duration.

use crate::dom::*;
use crate::engine::{Engine, Out, Plan};
use crate::util::sleep;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortController, HtmlVideoElement, MediaSource, MediaSourceReadyState, SourceBuffer};

const PROBE_TYPE: &str = "video/mp4; codecs=\"avc1.640028,mp4a.40.2\"";

pub type Cb<T> = Option<Rc<dyn Fn(T)>>;

pub struct Stream {
    video: HtmlVideoElement,
    url: String,
    pub engine: RefCell<Option<Engine>>,
    ms: RefCell<Option<MediaSource>>,
    sb: RefCell<Option<SourceBuffer>>,
    pub codecs: RefCell<String>,
    stopped: Cell<bool>,
    running: Cell<bool>,
    abort: RefCell<Option<AbortController>>,
    wake: RefCell<Option<js_sys::Function>>,
    top: Cell<Option<usize>>,
    pub on_top: RefCell<Option<Rc<dyn Fn()>>>,
    pub on_qualities: RefCell<Cb<Vec<String>>>,
    pub on_error: RefCell<Cb<String>>,
    pub on_active: RefCell<Cb<Option<usize>>>,
}

struct Fetched {
    text: String,
    bytes: Vec<u8>,
    url: String,
    headers_at: f64,
}

/// GET with retries: 503 + Retry-After (a rendition still starting) waits,
/// dropped connections retry; aborts end it.
async fn fetch_retry(url: &str, signal: Option<web_sys::AbortSignal>, binary: bool) -> Result<Fetched, String> {
    let until = now_ms() + 180_000.0;
    let mut attempt = 0;
    loop {
        let init = web_sys::RequestInit::new();
        init.set_credentials(web_sys::RequestCredentials::SameOrigin);
        if let Some(s) = &signal {
            init.set_signal(Some(s));
        }
        let r = JsFuture::from(win().fetch_with_str_and_init(url, &init)).await;
        let resp: web_sys::Response = match r.and_then(|r| r.dyn_into()) {
            Ok(r) => r,
            Err(_) => {
                if signal.as_ref().is_some_and(|s| s.aborted()) {
                    return Err("aborted".into());
                }
                attempt += 1;
                if now_ms() > until || attempt > 6 {
                    return Err("The connection failed.".into());
                }
                sleep(500 * attempt).await;
                continue;
            }
        };
        if resp.status() == 503 && now_ms() < until {
            let wait: f64 = resp.headers().get("retry-after").ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(3.0);
            sleep((wait.clamp(1.0, 15.0) * 1000.0) as i32).await;
            continue;
        }
        // Being re-encoded: no retrying, the server's own words.
        if resp.status() == nyxframe_player::REENCODING_STATUS {
            return Err(nyxframe_player::REENCODING_MSG.into());
        }
        if !resp.ok() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let headers_at = now_ms();
        let final_url = resp.url();
        if binary {
            let buf = JsFuture::from(resp.array_buffer().map_err(|_| "read")?).await.map_err(|_| if signal.as_ref().is_some_and(|s| s.aborted()) { "aborted".to_string() } else { "read".to_string() })?;
            return Ok(Fetched { text: String::new(), bytes: js_sys::Uint8Array::new(&buf).to_vec(), url: final_url, headers_at });
        }
        let text = JsFuture::from(resp.text().map_err(|_| "read")?).await.ok().and_then(|t| t.as_string()).unwrap_or_default();
        return Ok(Fetched { text, bytes: Vec::new(), url: final_url, headers_at });
    }
}

impl Stream {
    /// The engine path needs Media Source that decodes H.264 + AAC.
    pub fn supported() -> bool {
        js_sys::Reflect::has(&win(), &"MediaSource".into()).unwrap_or(false) && MediaSource::is_type_supported(PROBE_TYPE)
    }

    pub fn new(video: &HtmlVideoElement, url: &str) -> Rc<Stream> {
        Rc::new(Stream {
            video: video.clone(),
            url: url.to_string(),
            engine: RefCell::new(None),
            ms: RefCell::new(None),
            sb: RefCell::new(None),
            codecs: RefCell::new(String::new()),
            stopped: Cell::new(false),
            running: Cell::new(false),
            abort: RefCell::new(None),
            wake: RefCell::new(None),
            top: Cell::new(None),
            on_top: RefCell::new(None),
            on_qualities: RefCell::new(None),
            on_error: RefCell::new(None),
            on_active: RefCell::new(None),
        })
    }

    pub async fn start(self: &Rc<Self>, start_at: f64) -> Result<(), String> {
        let abs = web_sys::Url::new_with_base(&self.url, &win().location().href().unwrap_or_default()).map(|u| u.href()).unwrap_or_else(|_| self.url.clone());
        let master = fetch_retry(&self.url, None, false).await?;
        let mut e = Engine::new(&abs, &master.text);
        // Start Auto at what this browser measured last time, not at 480p.
        if let Some(bw) = store_get("nyx.player.bandwidth").and_then(|v| v.parse::<f64>().ok()).filter(|b| *b > 0.0) {
            e.set_start_estimate(bw);
        }
        let names = e.qualities();
        // The full-quality rung (the stream copy, named by its size).
        self.top.set((0..names.len()).find(|i| e.playlist_url(*i).contains("/hls/original/")));
        *self.engine.borrow_mut() = Some(e);
        let cb = self.on_qualities.borrow().clone();
        if let Some(cb) = cb {
            cb(names);
        }
        let ms = MediaSource::new().map_err(|_| "no media source")?;
        let src = web_sys::Url::create_object_url_with_source(&ms).map_err(|_| "media source url")?;
        let opened = js_sys::Promise::new(&mut |res, _| {
            once(&ms, "sourceopen", move |_| {
                let _ = res.call0(&JsValue::NULL);
            });
        });
        self.video.set_src(&src);
        let _ = JsFuture::from(opened).await;
        *self.ms.borrow_mut() = Some(ms);
        if let Some(e) = self.engine.borrow_mut().as_mut() {
            e.seek(start_at);
        }
        let s2 = self.clone();
        on(&self.video, "seeking", move |_| s2.on_seek());
        let s2 = self.clone();
        on(&self.video, "timeupdate", move |_| s2.kick());
        spawn(self.clone().run());
        Ok(())
    }

    /// Changes quality (None = automatic): drops what's buffered past the
    /// playhead and refetches from there.
    pub async fn set_quality(self: &Rc<Self>, index: Option<usize>) {
        let t = self.video.current_time();
        if let Some(e) = self.engine.borrow_mut().as_mut() {
            e.switch_quality(index, t + 0.5);
        }
        if let Some(a) = self.abort.borrow().as_ref() {
            a.abort();
        }
        if self.sb.borrow().is_some() {
            self.when_idle().await;
            self.flush_ahead(t + 0.5);
            self.when_idle().await;
        }
        self.kick();
    }

    pub fn buffered_end(&self, t: f64) -> f64 {
        let b = self.video.buffered();
        for i in 0..b.length() {
            let (s, e) = (b.start(i).unwrap_or(0.0), b.end(i).unwrap_or(0.0));
            if s <= t + 0.3 && e > t {
                return e;
            }
        }
        t
    }

    fn on_seek(self: &Rc<Self>) {
        let t = self.video.current_time();
        if self.buffered_end(t) - t > 0.5 {
            return;
        }
        if let Some(a) = self.abort.borrow().as_ref() {
            a.abort();
        }
        if let Some(e) = self.engine.borrow_mut().as_mut() {
            e.seek(t);
        }
        self.kick();
    }

    /// Wakes the loop early (seek, playhead moved, quality change).
    pub fn kick(self: &Rc<Self>) {
        let w = self.wake.borrow_mut().take();
        match w {
            Some(w) => {
                let _ = w.call0(&JsValue::NULL);
            }
            None => {
                if !self.running.get() && !self.stopped.get() {
                    spawn(self.clone().run());
                }
            }
        }
    }

    pub fn stop(&self) {
        self.stopped.set(true);
        if let Some(a) = self.abort.borrow().as_ref() {
            a.abort();
        }
        if let Some(w) = self.wake.borrow_mut().take() {
            let _ = w.call0(&JsValue::NULL);
        }
    }

    async fn idle(&self, ms: i32) {
        let p = js_sys::Promise::new(&mut |res, _| {
            let _ = win().set_timeout_with_callback_and_timeout_and_arguments_0(&res, ms);
            *self.wake.borrow_mut() = Some(res);
        });
        let _ = JsFuture::from(p).await;
        *self.wake.borrow_mut() = None;
    }

    async fn run(self: Rc<Self>) {
        if self.running.get() || self.stopped.get() {
            return;
        }
        self.running.set(true);
        if let Err(e) = self.clone().run_inner().await {
            if !self.stopped.get() {
                let cb = self.on_error.borrow().clone();
                if let Some(cb) = cb {
                    cb(e);
                }
            }
        }
        self.running.set(false);
    }

    async fn run_inner(self: Rc<Self>) -> Result<(), String> {
        while !self.stopped.get() {
            let t = self.video.current_time();
            let be = self.buffered_end(t);
            let cap = height_cap(&self.video);
            let plan = match self.engine.borrow_mut().as_mut() {
                Some(e) => {
                    e.set_height_cap(cap);
                    e.plan(t, be)
                }
                None => return Ok(()),
            };
            let is_top = |v: usize| self.top.get() == Some(v);
            let on_top = self.on_top.borrow().clone();
            if let Some(cb) = on_top {
                let hit = match &plan {
                    Plan::Playlist { variant, .. } | Plan::Segment { variant, .. } | Plan::Init { variant, .. } => is_top(*variant),
                    _ => false,
                };
                if hit {
                    self.stopped.set(true);
                    cb();
                    break;
                }
            }
            match plan {
                Plan::Playlist { variant, url } => {
                    let pl = fetch_retry(&url, None, false).await?;
                    if let Some(e) = self.engine.borrow_mut().as_mut() {
                        e.set_playlist(variant, &pl.text, Some(pl.url));
                    }
                    self.update_duration();
                }
                Plan::Init { variant, url } => {
                    let got = fetch_retry(&url, None, true).await?;
                    let mut eng = self.engine.borrow_mut();
                    let Some(e) = eng.as_mut() else { return Ok(()) };
                    if e.set_init(variant, got.bytes).is_err() {
                        e.mark_unsupported(variant);
                        if !e.playable() {
                            return Err("This video can't play in this browser.".into());
                        }
                        e.seek(self.video.current_time());
                    }
                }
                Plan::Segment { variant, index, url } => {
                    let ctrl = AbortController::new().map_err(|_| "abort")?;
                    let signal = ctrl.signal();
                    *self.abort.borrow_mut() = Some(ctrl);
                    let got = fetch_retry(&url, Some(signal.clone()), true).await;
                    let got = match got {
                        Ok(g) => g,
                        Err(_) if signal.aborted() => continue,
                        Err(e) => return Err(e),
                    };
                    // Body time only: the wait before the first byte says
                    // nothing about how much the connection carries.
                    let secs = ((now_ms() - got.headers_at) / 1000.0).max(0.05);
                    let pushed = {
                        let mut eng = self.engine.borrow_mut();
                        let Some(e) = eng.as_mut() else { return Ok(()) };
                        e.record_download(got.bytes.len() as f64, secs);
                        let bw = e.bandwidth();
                        if bw > 0.0 {
                            store_set("nyx.player.bandwidth", &(bw.round() as i64).to_string());
                        }
                        e.push(&got.bytes, variant, index)
                    };
                    let out = match pushed {
                        Ok(o) => o,
                        Err(msg) if msg.starts_with("unsupported") => {
                            let mut eng = self.engine.borrow_mut();
                            if let Some(e) = eng.as_mut() {
                                e.mark_unsupported(variant);
                                if !e.playable() {
                                    return Err(msg);
                                }
                                e.seek(self.video.current_time());
                            }
                            continue;
                        }
                        Err(msg) => return Err(msg),
                    };
                    let active = self.engine.borrow().as_ref().and_then(|e| e.active_quality());
                    let cb = self.on_active.borrow().clone();
                    if let Some(cb) = cb {
                        cb(active);
                    }
                    self.append(out).await?;
                    self.trim_behind(60.0);
                }
                Plan::End => {
                    self.update_duration();
                    let ms = self.ms.borrow().clone();
                    if let Some(ms) = ms {
                        let busy = self.sb.borrow().as_ref().is_some_and(|s| s.updating());
                        if ms.ready_state() == MediaSourceReadyState::Open && !busy {
                            let _ = ms.end_of_stream();
                        }
                    }
                    self.idle(2000).await;
                }
                Plan::Wait { seconds, reload } => {
                    self.idle((seconds * 1000.0) as i32).await;
                    if let Some((variant, url)) = reload {
                        if let Ok(pl) = fetch_retry(&url, None, false).await {
                            if let Some(e) = self.engine.borrow_mut().as_mut() {
                                e.set_playlist(variant, &pl.text, Some(pl.url));
                            }
                            self.update_duration();
                        }
                    }
                }
                Plan::Error => return Err("This video can't play in this browser.".into()),
            }
        }
        Ok(())
    }

    fn update_duration(&self) {
        let (d, ended) = match self.engine.borrow().as_ref() {
            Some(e) => (e.duration(), e.ended()),
            None => return,
        };
        let ms = self.ms.borrow();
        let Some(ms) = ms.as_ref() else { return };
        let busy = self.sb.borrow().as_ref().is_some_and(|s| s.updating());
        if d > 0.0 && ms.ready_state() == MediaSourceReadyState::Open && !busy {
            let cur = ms.duration();
            if !cur.is_finite() || cur < d || ended {
                ms.set_duration(d);
            }
        }
    }

    async fn append(&self, out: Out) -> Result<(), String> {
        let ty = format!("video/mp4; codecs=\"{}\"", out.codecs);
        if self.sb.borrow().is_none() {
            let ms = self.ms.borrow().clone().ok_or("media source")?;
            let sb = ms.add_source_buffer(&ty).map_err(|_| format!("unsupported: {}", out.codecs))?;
            sb.set_mode(web_sys::SourceBufferAppendMode::Segments);
            *self.sb.borrow_mut() = Some(sb);
            *self.codecs.borrow_mut() = out.codecs.clone();
        } else if *self.codecs.borrow() != out.codecs {
            self.when_idle().await;
            let sb = self.sb.borrow().clone();
            if let Some(sb) = sb {
                if call(&sb, "changeType", &[ty.clone().into()]).is_some() {
                    *self.codecs.borrow_mut() = out.codecs.clone();
                }
            }
        }
        if let Some(init) = out.init {
            self.append_buffer(&init).await?;
        }
        self.append_buffer(&out.data).await?;
        self.update_duration();
        Ok(())
    }

    async fn when_idle(&self) {
        let sb = self.sb.borrow().clone();
        let Some(sb) = sb else { return };
        if !sb.updating() {
            return;
        }
        let p = js_sys::Promise::new(&mut |res, _| {
            once(&sb, "updateend", move |_| {
                let _ = res.call0(&JsValue::NULL);
            });
        });
        let _ = JsFuture::from(p).await;
    }

    async fn append_buffer(&self, bytes: &[u8]) -> Result<(), String> {
        self.when_idle().await;
        let sb = self.sb.borrow().clone().ok_or("source buffer")?;
        let arr = js_sys::Uint8Array::from(bytes);
        if let Err(e) = sb.append_buffer_with_array_buffer_view(&arr) {
            let name = js_sys::Reflect::get(&e, &"name".into()).ok().and_then(|n| n.as_string()).unwrap_or_default();
            if name != "QuotaExceededError" {
                return Err(format!("append: {name}"));
            }
            self.trim_behind(10.0);
            self.when_idle().await;
            sb.append_buffer_with_array_buffer_view(&arr).map_err(|_| "The browser ran out of video memory.".to_string())?;
        }
        self.when_idle().await;
        Ok(())
    }

    /// Keeps about a minute behind the playhead; frees the rest.
    fn trim_behind(&self, keep: f64) {
        let t = self.video.current_time();
        let sb = self.sb.borrow();
        let Some(sb) = sb.as_ref() else { return };
        if sb.updating() || t < keep + 10.0 {
            return;
        }
        let _ = sb.remove(0.0, t - keep);
    }

    fn flush_ahead(&self, from: f64) {
        let sb = self.sb.borrow();
        let Some(sb) = sb.as_ref() else { return };
        if sb.updating() {
            return;
        }
        let d = self.ms.borrow().as_ref().map(|m| m.duration()).filter(|d| d.is_finite()).unwrap_or(1e9);
        if from < d {
            let _ = sb.remove(from, d);
        }
    }
}

/// Muted background playback (hover previews, the home hero): the engine
/// at 360p without controls. Browsers without Media Source get the master
/// playlist directly (Safari plays it natively).
pub async fn attach_background(video: &HtmlVideoElement, master_url: &str) -> Option<Rc<Stream>> {
    if !Stream::supported() {
        video.set_src(master_url);
        return None;
    }
    let s = Stream::new(video, master_url);
    let weak = Rc::downgrade(&s);
    *s.on_qualities.borrow_mut() = Some(Rc::new(move |names: Vec<String>| {
        if let Some(st) = weak.upgrade() {
            if let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case("360p")) {
                if let Some(e) = st.engine.borrow_mut().as_mut() {
                    e.set_quality(Some(i));
                }
            }
        }
    }));
    s.start(0.0).await.ok()?;
    Some(s)
}

/// The tallest rendition worth fetching for the player's size on screen
/// (device pixels, 1.4x room, so 720 tall on a 1x screen still gets 1080p).
/// Fullscreen, or a size the page can't tell: no limit.
fn height_cap(v: &web_sys::HtmlVideoElement) -> Option<u32> {
    if doc().fullscreen_element().is_some() {
        return None;
    }
    let h = v.client_height() as f64;
    if h < 50.0 {
        return None;
    }
    let dpr = win().device_pixel_ratio().max(1.0);
    Some((h * dpr * 1.4).round().max(360.0) as u32)
}
