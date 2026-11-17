//! Messages (/messages): conversations list (direct + groups + friends you
//! haven't messaged), the open conversation (polled every 4 s), sending,
//! and new group chats.

use crate::dom::*;
use crate::util::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlTextAreaElement, KeyboardEvent};

#[derive(Clone, PartialEq)]
struct Current {
    group: bool,
    id: i64,
}

struct M {
    threads: RefCell<Vec<Value>>,
    groups: RefCell<Vec<Value>>,
    friends: Vec<Value>,
    current: RefCell<Option<Current>>,
    timer: Cell<i32>,
    last_id: Cell<i64>,
    list: Element,
    msgs: Element,
    head: Element,
    composer: Element,
    filter: Element,
}

fn render_list(m: &M) {
    let qv = value(&m.filter).to_lowercase();
    let me = me();
    let threads = m.threads.borrow();
    let seen: Vec<i64> = threads.iter().map(|t| id(t, "user_id")).collect();
    let extra: Vec<Value> = m.friends.iter().filter(|f| !seen.contains(&id(f, "id"))).map(|f| json!({ "user_id": id(f, "id"), "username": f["username"], "display_name": f["display_name"], "avatar_url": f["avatar_url"], "last_message": "" })).collect();
    let cur = m.current.borrow().clone();
    let mut html = String::new();
    for g in m.groups.borrow().iter() {
        let name = s(g, "display_name").to_string();
        if !qv.is_empty() && !name.to_lowercase().contains(&qv) {
            continue;
        }
        let sub = g["last_message"].as_str().filter(|x| !x.is_empty()).map(str::to_string).unwrap_or_else(|| format!("{} members", arr(&g["members"]).len()));
        let on_ = cur.as_ref() == Some(&Current { group: true, id: id(g, "id") });
        html.push_str(&format!(
            r#"<button class="thread{}" data-kind="group" data-id="{}"><span class="avatar">{}</span><div><b>{}</b><span>{}</span></div></button>"#,
            if on_ { " on" } else { "" },
            id(g, "id"),
            esc(&initials(&name)),
            esc(&name),
            esc(&sub.chars().take(60).collect::<String>())
        ));
    }
    for t in threads.iter().chain(extra.iter()) {
        let name = t["display_name"].as_str().filter(|x| !x.is_empty()).or(t["username"].as_str()).unwrap_or("").to_string();
        if !qv.is_empty() && !name.to_lowercase().contains(&qv) {
            continue;
        }
        let last = s(t, "last_message");
        let sub = if last.is_empty() { "Say hi".to_string() } else { format!("{}{last}", if id(t, "last_sender_id") == me { "You: " } else { "" }) };
        let on_ = cur.as_ref() == Some(&Current { group: false, id: id(t, "user_id") });
        let unread = id(t, "unread_count");
        let tail = if unread > 0 {
            format!("<em>{unread}</em>")
        } else if !s(t, "last_message_at").is_empty() {
            format!("<small>{}</small>", ago(s(t, "last_message_at")))
        } else {
            String::new()
        };
        html.push_str(&format!(
            r#"<button class="thread{}" data-kind="dm" data-id="{}">{}{}<div><b>{}</b><span>{}</span></div>{tail}</button>"#,
            if on_ { " on" } else { "" },
            id(t, "user_id"),
            avatar(t, ""),
            if truthy(&t["is_online"]) { r#"<i class="online"></i>"# } else { "" },
            esc(&name),
            esc(&sub.chars().take(60).collect::<String>())
        ));
    }
    m.list.set_inner_html(if html.is_empty() { r#"<p class="dim pad">No conversations yet. Make friends to message them.</p>"# } else { &html });
}

fn bubble(m: &Value, group: bool) -> String {
    let mine = id(m, "sender_id") == me();
    format!(
        r#"<div class="bubble{}" data-mid="{}">{}<p>{}</p><span>{}</span></div>"#,
        if mine { " mine" } else { "" },
        id(m, "id"),
        if !mine && group { format!("<b>{}</b>", esc(m["display_name"].as_str().filter(|x| !x.is_empty()).or(m["username"].as_str()).unwrap_or(""))) } else { String::new() },
        esc(s(m, "body")),
        ago(s(m, "created_at"))
    )
}

fn api_path(c: &Current) -> String {
    if c.group { format!("/api/threads/{}/messages", c.id) } else { format!("/api/messages/{}", c.id) }
}

async fn load(m: &Rc<M>, scroll: bool) -> Result<(), ApiErr> {
    let Some(c) = m.current.borrow().clone() else { return Ok(()) };
    let d = get(&api_path(&c)).await?;
    let list = arr(&d["messages"]);
    let newest = list.last().map(|x| id(x, "id")).unwrap_or(0);
    if newest == m.last_id.get() && !scroll {
        return Ok(());
    }
    m.last_id.set(newest);
    let at_bottom = m.msgs.scroll_height() - m.msgs.scroll_top() - m.msgs.client_height() < 80;
    m.msgs.set_inner_html(&if list.is_empty() { r#"<div class="empty"><p>No messages yet.</p></div>"#.to_string() } else { list.iter().map(|x| bubble(x, c.group)).collect() });
    if scroll || at_bottom {
        m.msgs.set_scroll_top(m.msgs.scroll_height());
    }
    Ok(())
}

fn open(m: &Rc<M>, group: bool, cid: i64) {
    let m = m.clone();
    guard(async move {
        *m.current.borrow_mut() = Some(Current { group, id: cid });
        m.last_id.set(0);
        if let Some(chat) = q(".chat") {
            class(&chat, "in-convo", true);
        }
        if group {
            let g = m.groups.borrow().iter().find(|x| id(x, "id") == cid).cloned().unwrap_or_else(|| json!({ "display_name": "Group", "members": [] }));
            let members: Vec<String> = arr(&g["members"]).iter().map(|x| esc(x["display_name"].as_str().filter(|v| !v.is_empty()).or(x["username"].as_str()).unwrap_or(""))).collect();
            m.head.set_inner_html(&format!(
                r#"<button class="iconbtn back" aria-label="Back">‹</button><span class="avatar">{}</span><div><b>{}</b><span class="dim">{}</span></div>"#,
                esc(&initials(s(&g, "display_name"))),
                esc(s(&g, "display_name")),
                members.join(", ")
            ));
        } else {
            let t = m.threads.borrow().iter().find(|x| id(x, "user_id") == cid).cloned().or_else(|| m.friends.iter().find(|f| id(f, "id") == cid).cloned()).unwrap_or_default();
            m.head.set_inner_html(&format!(
                r#"<button class="iconbtn back" aria-label="Back">‹</button>{}<div><b>{}</b><a class="dim" href="/users/{}">@{}{}</a></div>"#,
                avatar(&t, ""),
                esc(t["display_name"].as_str().filter(|x| !x.is_empty()).or(t["username"].as_str()).unwrap_or("Conversation")),
                esc(s(&t, "username")),
                esc(s(&t, "username")),
                if truthy(&t["is_online"]) { " · online" } else { "" }
            ));
            for th in m.threads.borrow_mut().iter_mut() {
                if id(th, "user_id") == cid {
                    th["unread_count"] = json!(0);
                }
            }
        }
        if let Some(back) = qin(&m.head, ".back") {
            on(&back, "click", |_| {
                if let Some(chat) = q(".chat") {
                    class(&chat, "in-convo", false);
                }
            });
        }
        set_hidden(&m.composer, false);
        render_list(&m);
        load(&m, true).await?;
        if let Some(ta) = qin(&m.composer, "textarea") {
            focus(&ta);
        }
        replace_url(&if group { format!("/messages?group={cid}") } else { format!("/messages?user={cid}") });
        stop_every(m.timer.get());
        let m2 = m.clone();
        m.timer.set(every_handle(4000, move || {
            if !document_hidden() {
                let m3 = m2.clone();
                spawn(async move {
                    let _ = load(&m3, false).await;
                });
            }
        }));
        crate::app::refresh_dots();
        Ok(())
    });
}

pub fn start() {
    let b = boot();
    let (Some(list), Some(msgs), Some(head), Some(composer), Some(filter)) = (q("#thread-list"), q("#msgs"), q("#convo-head"), q("#composer"), q("#thread-filter")) else { return };
    let m = Rc::new(M {
        threads: RefCell::new(arr(&b["threads"])),
        groups: RefCell::new(arr(&b["groups"])),
        friends: arr(&b["friends"]),
        current: RefCell::new(None),
        timer: Cell::new(0),
        last_id: Cell::new(0),
        list,
        msgs,
        head,
        composer,
        filter,
    });
    {
        let m2 = m.clone();
        on(&m.list, "click", move |e| {
            if let Some(t) = closest(&e, ".thread") {
                let cid = data(&t, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
                open(&m2, data(&t, "kind").as_deref() == Some("group"), cid);
            }
        });
    }
    {
        let m2 = m.clone();
        on(&m.filter, "input", move |_| render_list(&m2));
    }
    if let Some(ta) = qin(&m.composer, "textarea").and_then(|t| t.dyn_into::<HtmlTextAreaElement>().ok()) {
        {
            let t2 = ta.clone();
            on(&ta, "input", move |_| {
                let _ = t2.style().set_property("height", "auto");
                let _ = t2.style().set_property("height", &format!("{}px", t2.scroll_height().min(160)));
            });
        }
        {
            let c2 = m.composer.clone();
            on(&ta, "keydown", move |e| {
                if e.dyn_ref::<KeyboardEvent>().is_some_and(|k| k.key() == "Enter" && !k.shift_key()) {
                    e.prevent_default();
                    if let Some(f) = c2.dyn_ref::<web_sys::HtmlFormElement>() {
                        let _ = f.request_submit();
                    }
                }
            });
        }
        let (m2, t2) = (m.clone(), ta.clone());
        on(&m.composer, "submit", move |e| {
            e.prevent_default();
            let body = t2.value().trim().to_string();
            let Some(c) = m2.current.borrow().clone() else { return };
            if body.is_empty() {
                return;
            }
            t2.set_value("");
            let _ = t2.style().set_property("height", "auto");
            let m3 = m2.clone();
            guard(async move {
                post(&api_path(&c), json!({ "body": body })).await?;
                load(&m3, true).await?;
                if !c.group {
                    let t = get("/api/messages/threads").await?;
                    *m3.threads.borrow_mut() = arr(&t["threads"]);
                    render_list(&m3);
                }
                Ok(())
            });
        });
    }
    if let (Some(dlg), Some(nb)) = (q("#group-dialog"), q("#new-group")) {
        let (m2, d2) = (m.clone(), dlg.clone());
        on(&nb, "click", move |_| {
            if let Some(gm) = q("#group-members") {
                let rows: String = m2.friends.iter().map(|f| format!(r#"<label class="check"><input type="checkbox" value="{}"> {}</label>"#, id(f, "id"), esc(f["display_name"].as_str().filter(|x| !x.is_empty()).or(f["username"].as_str()).unwrap_or("")))).collect();
                gm.set_inner_html(if rows.is_empty() { r#"<p class="dim">Add friends first.</p>"# } else { &rows });
            }
            dialog_open(&d2);
        });
        if let Some(form) = q("#group-form") {
            let (m2, f2) = (m.clone(), form.clone());
            on(&form, "submit", move |e| {
                if submitter_value(&e).as_deref() == Some("cancel") {
                    return;
                }
                e.prevent_default();
                let ids: Vec<i64> = qall("#group-members input:checked").iter().filter_map(|i| value(i).parse().ok()).collect();
                let name = fval(&f2, "name");
                let (m3, dlg) = (m2.clone(), dlg.clone());
                guard(async move {
                    let d = post("/api/threads", json!({ "member_ids": ids, "name": name })).await?;
                    let gid = id(&d["thread"], "id");
                    m3.groups.borrow_mut().insert(0, d["thread"].clone());
                    dialog_close(&dlg);
                    open(&m3, true, gid);
                    Ok(())
                });
            });
        }
    }
    render_list(&m);
    if id(&b, "open_group") > 0 {
        open(&m, true, id(&b, "open_group"));
    } else if id(&b, "open_user") > 0 {
        open(&m, false, id(&b, "open_user"));
    }
}
