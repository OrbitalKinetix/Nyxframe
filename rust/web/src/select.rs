//! Custom dropdowns: every `<select>` becomes a styled button and list (the
//! select stays in the form, hidden, and keeps the value — setting
//! `.value` from code updates the button too). Text inputs with
//! `data-suggest="<datalist id>"` (or `list=`) get the same list as typed
//! suggestions, ranked by `nyxframe_forms::rank`.

use crate::dom::*;
use crate::util::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{Element, HtmlInputElement, HtmlSelectElement, KeyboardEvent, Node};

const CHEVRON: &str = r#"<svg class="nsel-chev" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"#;

/// The one open list on the page.
struct Open {
    close: Rc<dyn Fn()>,
    owns: Rc<dyn Fn(&Node) -> bool>,
    place: Rc<dyn Fn()>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    /// Inputs' "names already used elsewhere" (the list leaves them out).
    static EXCLUDE: RefCell<Vec<(Element, Rc<dyn Fn() -> Vec<String>>)>> = const { RefCell::new(Vec::new()) };
}

/// Soft navigation: drop state tied to the old page's inputs.
pub(crate) fn reset() {
    OPEN.with(|o| o.borrow_mut().take());
    EXCLUDE.with(|e| e.borrow_mut().clear());
}

pub fn close_open() {
    let o = OPEN.with(|o| o.borrow_mut().take());
    if let Some(o) = o {
        (o.close)();
    }
}

fn set_open(o: Open) {
    OPEN.with(|x| *x.borrow_mut() = Some(o));
}

/// Registers which values another field already uses (left out of `inp`'s suggestions).
pub fn set_exclude(inp: &Element, f: Rc<dyn Fn() -> Vec<String>>) {
    EXCLUDE.with(|x| {
        let mut v = x.borrow_mut();
        v.retain(|(e, _)| e != inp && e.is_connected());
        v.push((inp.clone(), f));
    });
}

fn excluded(inp: &Element) -> Vec<String> {
    let f = EXCLUDE.with(|x| x.borrow().iter().find(|(e, _)| e == inp).map(|(_, f)| f.clone()));
    f.map(|f| f()).unwrap_or_default()
}

fn rand_id() -> String {
    format!("nsel-{:x}", (js_sys::Math::random() * 1e12) as u64)
}

/// A floating list anchored to `anchor`: (element, place()).
fn make_pop(anchor: &Element) -> (Element, Rc<dyn Fn()>) {
    let pop = make("div", "nsel-pop");
    let _ = pop.set_attribute("role", "listbox");
    pop.set_id(&rand_id());
    let host: Element = anchor.closest("dialog").ok().flatten().unwrap_or_else(|| doc().body().unwrap().into());
    let _ = host.append_child(&pop);
    let (p, a) = (pop.clone(), anchor.clone());
    let place: Rc<dyn Fn()> = Rc::new(move || {
        let w = win();
        let r = a.get_bounding_client_rect();
        let ih = w.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(800.0);
        let iw = w.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(1200.0);
        let below = ih - r.bottom() - 12.0;
        let above = r.top() - 12.0;
        let up = below < 220.0 && above > below;
        let max = (if up { above } else { below }).clamp(140.0, 320.0).max(140.0);
        let in_dialog = a.closest("dialog").ok().flatten().is_some();
        let (sx, sy) = if in_dialog { (0.0, 0.0) } else { (w.scroll_x().unwrap_or(0.0), w.scroll_y().unwrap_or(0.0)) };
        let left = r.left().min(iw - r.width().max(200.0) - 8.0).max(8.0) + sx;
        let top = (if up { r.top() - 6.0 } else { r.bottom() + 6.0 }) + sy;
        style(&p, "position", if in_dialog { "fixed" } else { "absolute" });
        style(&p, "min-width", &format!("{}px", r.width()));
        style(&p, "max-height", &format!("{max}px"));
        style(&p, "left", &format!("{left}px"));
        style(&p, "top", &format!("{top}px"));
        style(&p, "transform", if up { "translateY(-100%)" } else { "" });
    });
    (pop, place)
}

fn opt_text(o: &web_sys::HtmlOptionElement) -> String {
    o.text_content().unwrap_or_default()
}

fn options(sel: &HtmlSelectElement) -> Vec<web_sys::HtmlOptionElement> {
    let c = sel.options();
    (0..c.length()).filter_map(|i| c.get_with_index(i).and_then(|e| e.dyn_into().ok())).collect()
}

fn esc_lt(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;")
}

/// Makes `sel.value = x` / `sel.selectedIndex = i` repaint the button.
fn watch_property(sel: &HtmlSelectElement, prop: &str, paint: Rc<dyn Fn()>) {
    let Ok(ctor) = js_sys::Reflect::get(&win(), &"HTMLSelectElement".into()) else { return };
    let Ok(proto) = js_sys::Reflect::get(&ctor, &"prototype".into()) else { return };
    let desc = js_sys::Object::get_own_property_descriptor(&proto.into(), &prop.into());
    let (Ok(getter), Ok(setter)) = (js_sys::Reflect::get(&desc, &"get".into()), js_sys::Reflect::get(&desc, &"set".into())) else { return };
    let (Ok(getter), Ok(setter)) = (getter.dyn_into::<js_sys::Function>(), setter.dyn_into::<js_sys::Function>()) else { return };
    let (s1, s2) = (sel.clone(), sel.clone());
    let get = Closure::<dyn FnMut() -> JsValue>::new(move || getter.call0(&s1).unwrap_or(JsValue::UNDEFINED));
    let set = Closure::<dyn FnMut(JsValue)>::new(move |v: JsValue| {
        let _ = setter.call1(&s2, &v);
        paint();
    });
    let d = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&d, &"configurable".into(), &JsValue::TRUE);
    let _ = js_sys::Reflect::set(&d, &"get".into(), get.as_ref());
    let _ = js_sys::Reflect::set(&d, &"set".into(), set.as_ref());
    js_sys::Object::define_property(sel, &prop.into(), &d);
    get.forget();
    set.forget();
}

fn enhance_select(sel: HtmlSelectElement) {
    if sel.has_attribute("data-nsel") || sel.multiple() || sel.size() > 1 {
        return;
    }
    let _ = sel.set_attribute("data-nsel", "1");
    let wrap = make("div", "nsel");
    let btn = make("button", "nsel-btn");
    let _ = btn.set_attribute("type", "button");
    let _ = btn.set_attribute("aria-haspopup", "listbox");
    let _ = btn.set_attribute("aria-expanded", "false");
    let field = sel.closest(".field").ok().flatten();
    let label = field.as_ref().and_then(|f| qin(f, "label"));
    let lab = sel.get_attribute("aria-label").or_else(|| label.as_ref().and_then(|l| l.text_content())).unwrap_or_default();
    if !lab.is_empty() {
        let _ = btn.set_attribute("aria-label", &lab);
    }
    if let Some(parent) = sel.parent_node() {
        let _ = parent.insert_before(&wrap, Some(&sel));
    }
    let _ = wrap.append_child(&sel);
    let _ = wrap.append_child(&btn);
    class(&sel, "nsel-native", true);
    sel.set_tab_index(-1);
    let _ = sel.set_attribute("aria-hidden", "true");
    let paint: Rc<dyn Fn()> = {
        let (sel, btn) = (sel.clone(), btn.clone());
        Rc::new(move || {
            let o = options(&sel).into_iter().nth(sel.selected_index().max(0) as usize).filter(|_| sel.selected_index() >= 0);
            btn.set_inner_html(&format!("<span>{}</span>{CHEVRON}", o.as_ref().map(|o| esc_lt(&opt_text(o))).unwrap_or_default()));
            set_disabled(&btn, sel.disabled());
            class(&btn, "placeholder", o.as_ref().is_some_and(|o| o.value().is_empty()));
        })
    };
    watch_property(&sel, "value", paint.clone());
    watch_property(&sel, "selectedIndex", paint.clone());
    {
        let p = paint.clone();
        let cb = Closure::<dyn FnMut(js_sys::Array, web_sys::MutationObserver)>::new(move |_, _| p());
        if let Ok(mo) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) {
            let init = web_sys::MutationObserverInit::new();
            init.set_child_list(true);
            init.set_subtree(true);
            init.set_attributes(true);
            let f = js_sys::Array::new();
            f.push(&"disabled".into());
            f.push(&"selected".into());
            init.set_attribute_filter(&f);
            let _ = mo.observe_with_options(&sel, &init);
        }
        cb.forget();
    }
    let p = paint.clone();
    on(&sel, "change", move |_| p());
    if let Some(form) = sel.form() {
        let p = paint.clone();
        on(&form, "reset", move |_| {
            let p = p.clone();
            after(0, move || p());
        });
    }
    struct St {
        active: Cell<i32>,
        pop: RefCell<Option<(Element, Rc<dyn Fn()>)>>,
        typed: RefCell<String>,
        typed_at: Cell<f64>,
    }
    let st = Rc::new(St { active: Cell::new(-1), pop: RefCell::new(None), typed: RefCell::new(String::new()), typed_at: Cell::new(0.0) });
    let choose = {
        let sel = sel.clone();
        Rc::new(move |i: i32| {
            let Some(o) = options(&sel).into_iter().nth(i.max(0) as usize).filter(|_| i >= 0) else { return };
            if o.disabled() {
                return;
            }
            let changed = sel.selected_index() != i;
            sel.set_selected_index(i);
            if changed {
                for ev in ["input", "change"] {
                    let init = web_sys::EventInit::new();
                    init.set_bubbles(true);
                    if let Ok(e) = web_sys::Event::new_with_event_init_dict(ev, &init) {
                        let _ = sel.dispatch_event(&e);
                    }
                }
            }
        })
    };
    let mark = {
        let (st, sel, btn) = (st.clone(), sel.clone(), btn.clone());
        Rc::new(move || {
            let pop = st.pop.borrow();
            let Some((el, _)) = pop.as_ref() else { return };
            let kids = qall_in(el, "[data-i]");
            for (i, li) in kids.iter().enumerate() {
                class(li, "active", i as i32 == st.active.get());
                let _ = li.set_attribute("aria-selected", if i as i32 == sel.selected_index() { "true" } else { "false" });
            }
            if let Some(li) = kids.get(st.active.get().max(0) as usize).filter(|_| st.active.get() >= 0) {
                scroll_nearest(li);
                let _ = btn.set_attribute("aria-activedescendant", &li.id());
            }
        })
    };
    let close: Rc<dyn Fn()> = {
        let (st, wrap, btn) = (st.clone(), wrap.clone(), btn.clone());
        Rc::new(move || {
            if let Some((el, _)) = st.pop.borrow_mut().take() {
                el.remove();
            }
            class(&wrap, "open", false);
            let _ = btn.set_attribute("aria-expanded", "false");
            let _ = btn.remove_attribute("aria-activedescendant");
        })
    };
    let open: Rc<dyn Fn()> = {
        let (st, sel, btn, wrap, close, choose, mark) = (st.clone(), sel.clone(), btn.clone(), wrap.clone(), close.clone(), choose.clone(), mark.clone());
        Rc::new(move || {
            if sel.disabled() {
                return;
            }
            close_open();
            let (el, place) = make_pop(&btn);
            let _ = btn.set_attribute("aria-controls", &el.id());
            let pid = el.id();
            el.set_inner_html(
                &options(&sel)
                    .iter()
                    .enumerate()
                    .map(|(i, o)| format!(r#"<div role="option" id="{pid}-{i}" class="nsel-opt{}{}" data-i="{i}">{}</div>"#, if o.disabled() { " disabled" } else { "" }, if i as i32 == sel.selected_index() { " on" } else { "" }, esc_lt(&opt_text(o))))
                    .collect::<String>(),
            );
            on(&el, "pointerdown", |e| e.prevent_default());
            {
                let (choose, btn) = (choose.clone(), btn.clone());
                on(&el, "click", move |e| {
                    if let Some(i) = closest(&e, "[data-i]").and_then(|li| data(&li, "i")).and_then(|v| v.parse().ok()) {
                        choose(i);
                        close_open();
                        focus(&btn);
                    }
                });
            }
            {
                let (st, mark) = (st.clone(), mark.clone());
                on(&el, "pointermove", move |e| {
                    if let Some(i) = closest(&e, "[data-i]").and_then(|li| data(&li, "i")).and_then(|v| v.parse::<i32>().ok()) {
                        if i != st.active.get() {
                            st.active.set(i);
                            mark();
                        }
                    }
                });
            }
            st.active.set(sel.selected_index().max(0));
            class(&wrap, "open", true);
            let _ = btn.set_attribute("aria-expanded", "true");
            place();
            *st.pop.borrow_mut() = Some((el.clone(), place.clone()));
            mark();
            let (w2, el2, st2) = (wrap.clone(), el.clone(), st.clone());
            set_open(Open {
                close: close.clone(),
                owns: Rc::new(move |t: &Node| w2.contains(Some(t)) || el2.contains(Some(t))),
                place: Rc::new(move || {
                    if let Some((_, p)) = st2.pop.borrow().as_ref() {
                        p();
                    }
                }),
            });
        })
    };
    {
        let (st, open) = (st.clone(), open.clone());
        on(&btn, "click", move |_| {
            if st.pop.borrow().is_some() {
                close_open();
            } else {
                open();
            }
        });
    }
    {
        let (st, sel, open, choose, mark) = (st.clone(), sel.clone(), open.clone(), choose.clone(), mark.clone());
        on(&btn, "keydown", move |e| {
            let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
            let key = k.key();
            let opts = options(&sel);
            let n = opts.len() as i32;
            let step = |d: i32| {
                let mut i = st.active.get();
                for _ in 0..n {
                    i = (i + d + n) % n.max(1);
                    if !opts.get(i as usize).is_some_and(|o| o.disabled()) {
                        break;
                    }
                }
                i
            };
            let type_ahead = || -> i32 {
                let now = now_ms();
                let mut t = st.typed.borrow_mut();
                if now - st.typed_at.get() < 700.0 {
                    t.push_str(&key.to_lowercase());
                } else {
                    *t = key.to_lowercase();
                }
                st.typed_at.set(now);
                opts.iter().position(|o| opt_text(o).trim().to_lowercase().starts_with(t.as_str())).map_or(-1, |i| i as i32)
            };
            let open_now = st.pop.borrow().is_some();
            if !open_now {
                if ["ArrowDown", "ArrowUp", "Enter", " "].contains(&key.as_str()) {
                    e.prevent_default();
                    open();
                    return;
                }
                if key.chars().count() == 1 && !k.ctrl_key() && !k.meta_key() {
                    let i = type_ahead();
                    if i >= 0 {
                        choose(i);
                    }
                }
                return;
            }
            match key.as_str() {
                "ArrowDown" => {
                    e.prevent_default();
                    st.active.set(step(1));
                    mark();
                }
                "ArrowUp" => {
                    e.prevent_default();
                    st.active.set(step(-1));
                    mark();
                }
                "Home" => {
                    e.prevent_default();
                    st.active.set(0);
                    mark();
                }
                "End" => {
                    e.prevent_default();
                    st.active.set(n - 1);
                    mark();
                }
                "Enter" | " " => {
                    e.prevent_default();
                    choose(st.active.get());
                    close_open();
                }
                "Escape" | "Tab" => close_open(),
                _ if key.chars().count() == 1 => {
                    let i = type_ahead();
                    if i >= 0 {
                        st.active.set(i);
                        mark();
                    }
                }
                _ => {}
            }
        });
    }
    // Clicking the field's label opens it, like a native select.
    if let Some(l) = label.filter(|l| !l.contains(Some(&sel))) {
        let b = btn.clone();
        on(&l, "click", move |e| {
            e.prevent_default();
            focus(&b);
        });
    }
    paint();
}

fn suggest(inp: HtmlInputElement) {
    struct St {
        pop: RefCell<Option<(Element, Rc<dyn Fn()>)>>,
        items: RefCell<Vec<String>>,
        active: Cell<i32>,
    }
    let st = Rc::new(St { pop: RefCell::new(None), items: RefCell::new(Vec::new()), active: Cell::new(-1) });
    let el: Element = inp.clone().into();
    let list_values = {
        let inp = inp.clone();
        move || -> Vec<String> {
            let Some(id) = inp.get_attribute("data-suggest") else { return Vec::new() };
            let Some(dl) = doc().get_element_by_id(&id) else { return Vec::new() };
            qall_in(&dl, "option").iter().map(|o| o.get_attribute("value").unwrap_or_default()).filter(|v| !v.is_empty()).collect()
        }
    };
    let close: Rc<dyn Fn()> = {
        let (st, inp) = (st.clone(), inp.clone());
        Rc::new(move || {
            if let Some((p, _)) = st.pop.borrow_mut().take() {
                p.remove();
            }
            let _ = inp.set_attribute("aria-expanded", "false");
            let _ = inp.remove_attribute("aria-activedescendant");
        })
    };
    let mark = {
        let (st, inp) = (st.clone(), inp.clone());
        Rc::new(move || {
            let pop = st.pop.borrow();
            let Some((p, _)) = pop.as_ref() else { return };
            let kids = qall_in(p, "[data-i]");
            for (i, li) in kids.iter().enumerate() {
                class(li, "active", i as i32 == st.active.get());
            }
            match kids.get(st.active.get().max(0) as usize).filter(|_| st.active.get() >= 0) {
                Some(li) => {
                    scroll_nearest(li);
                    let _ = inp.set_attribute("aria-activedescendant", &li.id());
                }
                None => {
                    let _ = inp.remove_attribute("aria-activedescendant");
                }
            }
        })
    };
    let pick = {
        let inp = inp.clone();
        Rc::new(move |v: String| {
            inp.set_value(&v);
            for ev in ["input", "change"] {
                let init = web_sys::EventInit::new();
                init.set_bubbles(true);
                if let Ok(e) = web_sys::Event::new_with_event_init_dict(ev, &init) {
                    let _ = inp.dispatch_event(&e);
                }
            }
            close_open();
        })
    };
    let render: Rc<dyn Fn()> = {
        let (st, inp, el, close, pick) = (st.clone(), inp.clone(), el.clone(), close.clone(), pick.clone());
        Rc::new(move || {
            if doc().active_element().as_ref() != Some(&el) {
                return;
            }
            let all = list_values();
            let used = excluded(&el);
            let pool: Vec<String> = all.into_iter().filter(|v| !used.iter().any(|u| nyxframe_forms::same_name(u, v))).collect();
            let q = inp.value();
            let idx = nyxframe_forms::rank(&q, &pool, 40);
            let items: Vec<String> = idx.iter().filter_map(|i| pool.get(*i as usize).cloned()).collect();
            let exact = items.len() == 1 && nyxframe_forms::same_name(&items[0], &q) && items[0] == q.trim();
            if items.is_empty() || exact {
                close();
                return;
            }
            if st.pop.borrow().is_none() {
                close_open();
                let (p, place) = make_pop(&el);
                let _ = inp.set_attribute("aria-controls", &p.id());
                let _ = inp.set_attribute("aria-expanded", "true");
                class(&p, "suggest", true);
                on(&p, "pointerdown", |e| e.prevent_default());
                let (st2, pick2) = (st.clone(), pick.clone());
                on(&p, "click", move |e| {
                    if let Some(i) = closest(&e, "[data-i]").and_then(|li| data(&li, "i")).and_then(|v| v.parse::<usize>().ok()) {
                        let v = st2.items.borrow().get(i).cloned();
                        if let Some(v) = v {
                            pick2(v);
                        }
                    }
                });
                *st.pop.borrow_mut() = Some((p.clone(), place));
                let (el2, p2, st3) = (el.clone(), p.clone(), st.clone());
                set_open(Open {
                    close: close.clone(),
                    owns: Rc::new(move |t: &Node| el2.is_same_node(Some(t)) || p2.contains(Some(t))),
                    place: Rc::new(move || {
                        if let Some((_, pl)) = st3.pop.borrow().as_ref() {
                            pl();
                        }
                    }),
                });
            }
            st.active.set(-1);
            let pop = st.pop.borrow();
            if let Some((p, place)) = pop.as_ref() {
                let pid = p.id();
                p.set_inner_html(&items.iter().enumerate().map(|(i, v)| format!(r#"<div role="option" id="{pid}-{i}" class="nsel-opt" data-i="{i}">{}</div>"#, esc_lt(v))).collect::<String>());
                place();
            }
            *st.items.borrow_mut() = items;
        })
    };
    let _ = inp.set_attribute("role", "combobox");
    let _ = inp.set_attribute("aria-autocomplete", "list");
    let _ = inp.set_attribute("aria-expanded", "false");
    for ev in ["input", "focus"] {
        let r = render.clone();
        on(&inp, ev, move |_| r());
    }
    {
        let (st, el) = (st.clone(), el.clone());
        on(&inp, "blur", move |_| {
            let (st, el) = (st.clone(), el.clone());
            after(120, move || {
                if doc().active_element().as_ref() != Some(&el) && st.pop.borrow().is_some() {
                    close_open();
                }
            });
        });
    }
    {
        let (st, render, mark, pick) = (st.clone(), render.clone(), mark.clone(), pick.clone());
        on(&inp, "keydown", move |e| {
            let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
            let key = k.key();
            if st.pop.borrow().is_none() {
                if key == "ArrowDown" {
                    e.prevent_default();
                    render();
                }
                return;
            }
            let len = st.items.borrow().len() as i32;
            match key.as_str() {
                "ArrowDown" => {
                    e.prevent_default();
                    st.active.set((st.active.get() + 1).min(len - 1));
                    mark();
                }
                "ArrowUp" => {
                    e.prevent_default();
                    st.active.set((st.active.get() - 1).max(-1));
                    mark();
                }
                "Enter" if st.active.get() >= 0 => {
                    e.prevent_default();
                    let v = st.items.borrow().get(st.active.get() as usize).cloned();
                    if let Some(v) = v {
                        pick(v);
                    }
                }
                "Escape" => {
                    e.prevent_default();
                    close_open();
                }
                "Tab" => close_open(),
                _ => {}
            }
        });
    }
}

fn enhance_input(inp: HtmlInputElement) {
    if inp.has_attribute("data-nsug") {
        return;
    }
    let _ = inp.set_attribute("data-nsug", "1");
    if let Some(l) = inp.get_attribute("list") {
        let _ = inp.set_attribute("data-suggest", &l);
        let _ = inp.remove_attribute("list");
    }
    suggest(inp);
}

/// Enhances the selects and suggestion inputs inside `root`.
pub fn enhance(root: &Element) {
    if root.matches("select").unwrap_or(false) {
        if let Ok(s) = root.clone().dyn_into() {
            enhance_select(s);
        }
    }
    for s in qall_in(root, "select") {
        if let Ok(s) = s.dyn_into() {
            enhance_select(s);
        }
    }
    let sel = "input[data-suggest], input[list]";
    if root.matches(sel).unwrap_or(false) {
        if let Ok(i) = root.clone().dyn_into() {
            enhance_input(i);
        }
    }
    for i in qall_in(root, sel) {
        if let Ok(i) = i.dyn_into() {
            enhance_input(i);
        }
    }
}

pub fn start() {
    let Some(body) = doc().body() else { return };
    let b: Element = body.clone().into();
    enhance(&b);
    // Lists added later (rendered by code) get the same treatment.
    let cb = Closure::<dyn FnMut(js_sys::Array, web_sys::MutationObserver)>::new(move |muts: js_sys::Array, _| {
        for m in muts.iter() {
            let Ok(m) = m.dyn_into::<web_sys::MutationRecord>() else { continue };
            let added = m.added_nodes();
            for i in 0..added.length() {
                if let Some(e) = added.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    enhance(&e);
                }
            }
        }
    });
    if let Ok(mo) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) {
        let init = web_sys::MutationObserverInit::new();
        init.set_child_list(true);
        init.set_subtree(true);
        let _ = mo.observe_with_options(&body, &init);
    }
    cb.forget();
    // Clicks outside close the open list; resizing closes it; scrolling moves it.
    on_capture(&doc(), "pointerdown", |e| {
        let Some(t) = e.target().and_then(|t| t.dyn_into::<Node>().ok()) else { return };
        let owns = OPEN.with(|o| o.borrow().as_ref().map(|o| o.owns.clone()));
        if let Some(owns) = owns {
            if !owns(&t) {
                close_open();
            }
        }
    });
    on(&win(), "resize", |_| close_open());
    on_capture(&doc(), "scroll", |e| {
        let inside = e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| t.closest(".nsel-pop").ok().flatten().is_some());
        if inside {
            return;
        }
        let place = OPEN.with(|o| o.borrow().as_ref().map(|o| o.place.clone()));
        if let Some(p) = place {
            p();
        }
    });
}
