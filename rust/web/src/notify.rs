//! Pop-up notification cards (console style): a dark glass card slides in at
//! the top right with an icon or artwork, a small heading, a title and a
//! line of text, then slips away after a few seconds; a thin bar shows the
//! time left. Hovering holds it; clicking opens its link; up to three stack.
//!
//! Used by background music (every track change), new notifications and new
//! messages (bell polling in `app`), and anything else that wants one.

use crate::dom::*;
use std::cell::Cell;
use std::rc::Rc;
use web_sys::Element;

/// One card.
pub struct Pop {
    /// Inner HTML of the square on the left (an `<img>` or an `<svg>`).
    pub art: String,
    /// Small uppercase heading ("Now playing", "Notification").
    pub kicker: String,
    pub title: String,
    pub body: String,
    pub href: Option<String>,
    /// Buttons: (label, action). The card closes after an action.
    pub actions: Vec<(String, Rc<dyn Fn()>)>,
    /// How long it stays (ms).
    pub ms: i32,
    /// Cards with the same key replace each other (e.g. "music").
    pub key: Option<String>,
}

impl Default for Pop {
    fn default() -> Self {
        Self { art: String::new(), kicker: String::new(), title: String::new(), body: String::new(), href: None, actions: Vec::new(), ms: 5200, key: None }
    }
}

const MAX_VISIBLE: usize = 3;

fn stack() -> Element {
    q(".nx-pops").unwrap_or_else(|| {
        let s = make("div", "nx-pops");
        let _ = s.set_attribute("aria-live", "polite");
        if let Some(b) = doc().body() {
            let _ = b.append_child(&s);
        }
        s
    })
}

fn dismiss(card: &Element) {
    if has_class(card, "out") {
        return;
    }
    class(card, "out", true);
    let c = card.clone();
    after_keep(360, move || c.remove());
}

/// Shows a card. Respects the visitor's reduced-motion setting (no slide).
pub fn pop(p: Pop) {
    let s = stack();
    if let Some(k) = &p.key {
        for old in qall_in(&s, &format!("[data-key=\"{}\"]", esc(k))) {
            old.remove();
        }
    }
    let live: Vec<Element> = qall_in(&s, ".nx-pop:not(.out)");
    if live.len() >= MAX_VISIBLE {
        dismiss(&live[0]);
    }
    let card = make("div", "nx-pop");
    if let Some(k) = &p.key {
        let _ = card.set_attribute("data-key", k);
    }
    let _ = card.set_attribute("role", "status");
    let _ = card.set_attribute("style", &format!("--nx-pop-ms:{}ms", p.ms));
    let actions: String = p.actions.iter().enumerate().map(|(i, (l, _))| format!(r#"<button data-i="{i}">{}</button>"#, esc(l))).collect();
    card.set_inner_html(&format!(
        r#"<div class="nx-pop-art">{}</div><div class="nx-pop-text"><small>{}</small><b>{}</b>{}{}</div><button class="nx-pop-x" aria-label="Dismiss">×</button><i class="nx-pop-time"></i>"#,
        p.art,
        esc(&p.kicker),
        esc(&p.title),
        if p.body.is_empty() { String::new() } else { format!("<span>{}</span>", esc(&p.body)) },
        if actions.is_empty() { String::new() } else { format!(r#"<div class="nx-pop-acts">{actions}</div>"#) }
    ));
    let _ = s.append_child(&card);
    // Next frame: slide in.
    let c = card.clone();
    after_keep(16, move || class(&c, "in", true));

    // Timer that pauses while hovered.
    let left = Rc::new(Cell::new(p.ms as f64));
    let since = Rc::new(Cell::new(now_ms()));
    let timer = Rc::new(Cell::new(0));
    let arm = {
        let (card, left, since, timer) = (card.clone(), left.clone(), since.clone(), timer.clone());
        Rc::new(move || {
            since.set(now_ms());
            let c = card.clone();
            timer.set(after_keep(left.get().max(0.0) as i32, move || dismiss(&c)));
        })
    };
    arm();
    {
        let (left, since, timer, c) = (left.clone(), since.clone(), timer.clone(), card.clone());
        on(&card, "mouseenter", move |_| {
            cancel(timer.get());
            left.set(left.get() - (now_ms() - since.get()));
            class(&c, "held", true);
        });
    }
    {
        let (arm, c) = (arm.clone(), card.clone());
        on(&card, "mouseleave", move |_| {
            class(&c, "held", false);
            arm();
        });
    }
    let actions = p.actions;
    let href = p.href;
    let c = card.clone();
    on(&card, "click", move |e| {
        if let Some(b) = closest(&e, ".nx-pop-acts button") {
            e.stop_propagation();
            if let Some((_, f)) = data(&b, "i").and_then(|i| i.parse::<usize>().ok()).and_then(|i| actions.get(i)) {
                f();
            }
            dismiss(&c);
            return;
        }
        if closest(&e, ".nx-pop-x").is_some() {
            dismiss(&c);
            return;
        }
        if let Some(h) = &href {
            go(h);
        }
        dismiss(&c);
    });
}

/// Artwork for a track: a two-colour gradient picked from its title (so a
/// track always gets the same art) with a note on top.
pub fn track_art(title: &str) -> String {
    let h = title.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    let (a, b) = (h % 360, (h / 360 + 140) % 360);
    format!(
        r#"<div class="nx-art" style="background:linear-gradient(135deg,hsl({a} 70% 52%),hsl({b} 70% 30%))"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 18V5l11-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="17" cy="16" r="3"/></svg><span class="nx-eq"><i></i><i></i><i></i></span></div>"#
    )
}

/// The site mark as card art (notifications without a picture).
pub fn mark_art() -> String {
    r#"<div class="nx-art nx-art-mark"><svg viewBox="0 0 64 64" aria-hidden="true"><path d="M19 45V19l26 26V19"/></svg></div>"#.to_string()
}
