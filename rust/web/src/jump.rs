//! Quick jump (Ctrl/Cmd+K or "/"): posts, people and pages as you type;
//! arrows + Enter to go, Shift+Enter searches everything.

use crate::dom::*;
use crate::util::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, KeyboardEvent};

const PAGES: &[(&str, &str)] = &[
    ("Home", "/"), ("Browse", "/browse"), ("Trending", "/trending"), ("Search", "/search"), ("People", "/users"),
    ("Library", "/library"), ("For you", "/for-you"), ("Following", "/following"), ("Liked", "/liked"), ("Collections", "/collections"),
    ("Notifications", "/notifications"), ("Messages", "/messages"), ("Friends", "/friends"), ("Upload", "/upload"), ("Studio", "/studio"),
    ("Settings", "/settings"), ("Year in review", "/year-recap"), ("Visual search", "/visual-search"), ("Status", "/status"), ("Apps", "/other-projects"),
    ("API", "/api-docs"), ("Constellation map", "/constellation"), ("Night Gallery", "/night-gallery"),
];

#[derive(Clone)]
struct Item {
    group: &'static str,
    title: String,
    sub: String,
    img: String,
    href: String,
}

fn pages_for(q: &str) -> Vec<Item> {
    let ql = q.to_lowercase();
    PAGES
        .iter()
        .filter(|(t, _)| q.is_empty() || t.to_lowercase().contains(&ql))
        .take(if q.is_empty() { 8 } else { 5 })
        .map(|(t, h)| Item { group: "Pages", title: t.to_string(), sub: String::new(), img: String::new(), href: h.to_string() })
        .collect()
}

struct Jump {
    boxed: Element,
    input: web_sys::HtmlInputElement,
    list: Element,
    items: RefCell<Vec<Item>>,
    active: Cell<usize>,
    seq: Cell<u32>,
    timer: Cell<i32>,
    prev_focus: Option<Element>,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Jump>>> = const { RefCell::new(None) };
}

/// Soft navigation: forget the open palette (its element goes with the page).
pub(crate) fn reset() {
    OPEN.with(|o| o.borrow_mut().take());
}

fn paint(j: &Jump) {
    let items = j.items.borrow();
    if items.is_empty() {
        j.list.set_inner_html(&format!(r#"<p class="qj-empty">{}</p>"#, if j.input.value().trim().is_empty() { "Type to search." } else { "Nothing here yet. Enter searches everything." }));
        return;
    }
    let mut group = "";
    let mut html = String::new();
    for (i, it) in items.iter().enumerate() {
        if it.group != group {
            group = it.group;
            html.push_str(&format!(r#"<div class="qj-group">{}</div>"#, esc(group)));
        }
        let pic = if it.img.is_empty() { format!(r#"<span class="qj-ic">{}</span>"#, esc(&it.title.chars().take(1).collect::<String>())) } else { format!(r#"<img src="{}" alt="" loading="lazy">"#, esc(&it.img)) };
        let on_ = i == j.active.get();
        html.push_str(&format!(
            r#"<a class="qj-item{}" id="qj-{i}" role="option" aria-selected="{on_}" data-i="{i}" href="{}">{pic}<span><b>{}</b>{}</span></a>"#,
            if on_ { " on" } else { "" },
            esc(&it.href),
            esc(&it.title),
            if it.sub.is_empty() { String::new() } else { format!("<small>{}</small>", esc(&it.sub)) }
        ));
    }
    j.list.set_inner_html(&html);
    let _ = j.input.set_attribute("aria-activedescendant", &format!("qj-{}", j.active.get()));
    if let Some(on_) = qin(&j.list, ".on") {
        scroll_nearest(&on_);
    }
}

fn close(j: &Jump) {
    j.boxed.remove();
    OPEN.with(|o| *o.borrow_mut() = None);
    if let Some(p) = &j.prev_focus {
        focus(p);
    }
}

fn go_to(j: &Jump, item: Option<Item>, all: bool) {
    let q = j.input.value().trim().to_string();
    let href = match (all, item) {
        (false, Some(it)) => it.href,
        _ if q.is_empty() => "/search".into(),
        _ => format!("/search?q={}", enc(&q)),
    };
    close(j);
    go(&href);
}

fn run(j: Rc<Jump>) {
    let q = j.input.value().trim().to_string();
    let mine = j.seq.get() + 1;
    j.seq.set(mine);
    *j.items.borrow_mut() = pages_for(&q);
    j.active.set(0);
    paint(&j);
    if q.chars().count() < 2 {
        return;
    }
    spawn(async move {
        let (media, users) = futures_join(get(&format!("/api/media?q={}&limit=6", enc(&q))), get(&format!("/api/users/search?q={}&limit=4", enc(&q)))).await;
        if j.seq.get() != mine {
            return;
        }
        let mut items: Vec<Item> = arr(&media.unwrap_or_default()["media"])
            .iter()
            .map(|m| Item {
                group: "Posts",
                title: m["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Untitled").to_string(),
                sub: [m["display_name"].as_str().or(m["username"].as_str()), m["category_name"].as_str()].iter().flatten().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · "),
                img: s(m, "thumb_url").to_string(),
                href: format!("/media/{}", id(m, "id")),
            })
            .collect();
        items.extend(arr(&users.unwrap_or_default()["users"]).iter().map(|u| Item {
            group: "People",
            title: u["display_name"].as_str().filter(|t| !t.is_empty()).or(u["username"].as_str()).unwrap_or("").to_string(),
            sub: format!("@{}", s(u, "username")),
            img: s(u, "avatar_url").to_string(),
            href: format!("/users/{}", enc(s(u, "username"))),
        }));
        items.extend(pages_for(&q));
        *j.items.borrow_mut() = items;
        j.active.set(0);
        paint(&j);
    });
}

/// Both requests at once.
async fn futures_join<A, B>(a: A, b: B) -> (A::Output, B::Output)
where
    A: std::future::Future,
    B: std::future::Future,
{
    let pa = std::pin::pin!(a);
    let pb = std::pin::pin!(b);
    let mut pa = Some(pa);
    let mut pb = Some(pb);
    let mut ra = None;
    let mut rb = None;
    std::future::poll_fn(|cx| {
        if let Some(f) = pa.as_mut() {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(cx) {
                ra = Some(v);
                pa = None;
            }
        }
        if let Some(f) = pb.as_mut() {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(cx) {
                rb = Some(v);
                pb = None;
            }
        }
        if pa.is_none() && pb.is_none() { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
    })
    .await;
    (ra.unwrap(), rb.unwrap())
}


fn open() {
    if let Some(j) = OPEN.with(|o| o.borrow().clone()) {
        let _ = j.input.focus();
        j.input.select();
        return;
    }
    let boxed = make("div", "qj");
    boxed.set_inner_html(
        r#"<div class="qj-card" role="dialog" aria-modal="true" aria-label="Quick jump">
      <div class="qj-field"><input type="search" placeholder="Jump to a post, person or page…" autocomplete="off" spellcheck="false" role="combobox" aria-expanded="true" aria-controls="qj-list"><kbd>Esc</kbd></div>
      <div class="qj-list" id="qj-list" role="listbox"></div>
      <div class="qj-foot"><span><kbd>↑</kbd><kbd>↓</kbd> move</span><span><kbd>Enter</kbd> open</span><span><kbd>Shift</kbd>+<kbd>Enter</kbd> search all</span></div>
    </div>"#,
    );
    if let Some(b) = doc().body() {
        let _ = b.append_child(&boxed);
    }
    let (Some(input), Some(list)) = (qin(&boxed, "input").and_then(|i| i.dyn_into::<web_sys::HtmlInputElement>().ok()), qin(&boxed, ".qj-list")) else { return };
    let j = Rc::new(Jump { boxed: boxed.clone(), input: input.clone(), list: list.clone(), items: RefCell::new(Vec::new()), active: Cell::new(0), seq: Cell::new(0), timer: Cell::new(0), prev_focus: doc().active_element() });
    OPEN.with(|o| *o.borrow_mut() = Some(j.clone()));
    {
        let j2 = j.clone();
        on_capture(&doc(), "keydown", move |e| {
            if OPEN.with(|o| o.borrow().as_ref().is_none_or(|x| !Rc::ptr_eq(x, &j2))) {
                return;
            }
            let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
            let n = j2.items.borrow().len();
            match k.key().as_str() {
                "Escape" => {
                    e.prevent_default();
                    close(&j2);
                }
                "ArrowDown" if n > 0 => {
                    e.prevent_default();
                    j2.active.set((j2.active.get() + 1) % n);
                    paint(&j2);
                }
                "ArrowUp" if n > 0 => {
                    e.prevent_default();
                    j2.active.set((j2.active.get() + n - 1) % n);
                    paint(&j2);
                }
                "Enter" => {
                    e.prevent_default();
                    let it = j2.items.borrow().get(j2.active.get()).cloned();
                    go_to(&j2, it, k.shift_key());
                }
                "Tab" => {
                    e.prevent_default();
                    let _ = j2.input.focus();
                }
                _ => {}
            }
        });
    }
    {
        let j2 = j.clone();
        on(&input, "input", move |_| {
            cancel(j2.timer.get());
            let j3 = j2.clone();
            j2.timer.set(after(120, move || run(j3)));
        });
    }
    {
        let (j2, b2) = (j.clone(), boxed.clone());
        on(&boxed, "pointerdown", move |e| {
            if e.target().and_then(|t| t.dyn_into::<Element>().ok()).as_ref() == Some(&b2) {
                close(&j2);
            }
        });
    }
    {
        let j2 = j.clone();
        on(&list, "click", move |e| {
            let Some(a) = closest(&e, "[data-i]") else { return };
            let m = e.dyn_ref::<web_sys::MouseEvent>();
            if m.is_some_and(|m| m.ctrl_key() || m.meta_key() || m.button() != 0) {
                return;
            }
            e.prevent_default();
            let it = data(&a, "i").and_then(|i| i.parse::<usize>().ok()).and_then(|i| j2.items.borrow().get(i).cloned());
            go_to(&j2, it, false);
        });
    }
    {
        let j2 = j.clone();
        on(&list, "pointermove", move |e| {
            if let Some(i) = closest(&e, "[data-i]").and_then(|a| data(&a, "i")).and_then(|i| i.parse::<usize>().ok()) {
                if i != j2.active.get() {
                    j2.active.set(i);
                    paint(&j2);
                }
            }
        });
    }
    run(j.clone());
    let _ = input.focus();
}

pub fn start() {
    on(&doc(), "keydown", |e| {
        let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
        let typing = e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| t.closest("input, textarea, select, [contenteditable=true]").ok().flatten().is_some());
        let key = k.key().to_lowercase();
        if (k.ctrl_key() || k.meta_key()) && !k.shift_key() && !k.alt_key() && key == "k" {
            e.prevent_default();
            open();
        } else if key == "/" && !typing && !k.ctrl_key() && !k.meta_key() && !k.alt_key() {
            e.prevent_default();
            open();
        }
    });
    for b in qall("[data-quick-jump]") {
        on(&b, "click", |e| {
            e.prevent_default();
            open();
        });
    }
}
