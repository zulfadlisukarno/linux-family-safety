//! Spike-only parent page: a tiny HTTP server with approve/deny buttons.
//!
//! It is protected by a random key in the URL (`/?key=…`) and is meant for
//! testing on a home network only. Step 2 replaces it with the hub's web app
//! over HTTPS.

use crate::server::Agent;
use lfs_proto::{Reply, TIME_CHOICES_MIN};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

pub fn serve(listener: TcpListener, agent: Arc<Agent>, key: String) {
    let key = Arc::new(key);
    for conn in listener.incoming().flatten() {
        let (a, k) = (agent.clone(), key.clone());
        thread::spawn(move || {
            let _ = handle(conn, &a, &k);
        });
    }
}

struct HttpRequest {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    form: Vec<(String, String)>,
}

fn parse(stream: &TcpStream) -> std::io::Result<Option<HttpRequest>> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut r = BufReader::new(stream.take(64 * 1024));
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Ok(None);
    };
    let (method, target) = (method.to_owned(), target.to_owned());
    let mut len = 0usize;
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().unwrap_or(0).min(8 * 1024);
            }
        }
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    let (path, qs) = target.split_once('?').unwrap_or((&target, ""));
    Ok(Some(HttpRequest {
        method,
        path: path.to_owned(),
        query: parse_urlencoded(qs),
        form: parse_urlencoded(&String::from_utf8_lossy(&body)),
    }))
}

fn parse_urlencoded(s: &str) -> Vec<(String, String)> {
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn get<'a>(kv: &'a [(String, String)], k: &str) -> Option<&'a str> {
    kv.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn respond(mut s: &TcpStream, status: &str, extra: &str, body: &str) -> std::io::Result<()> {
    write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nConnection: close\r\n{extra}\r\n{body}",
        body.len()
    )
}

fn label(min: u32) -> String {
    match min {
        m if m < 60 => format!("{m} min"),
        60 => "1 hour".into(),
        m => format!("{} hours", m / 60),
    }
}

fn handle(stream: TcpStream, agent: &Agent, key: &str) -> std::io::Result<()> {
    let Some(req) = parse(&stream)? else {
        return Ok(());
    };
    let given = get(&req.query, "key")
        .or_else(|| get(&req.form, "key"))
        .unwrap_or("");
    if !same(given, key) {
        return respond(
            &stream,
            "403 Forbidden",
            "",
            "<h1>Forbidden</h1><p>Open the link with the parent key.</p>",
        );
    }
    let k = esc(key);
    let back = format!("Location: /?key={k}\r\n");
    let msg = match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => None,
        ("POST", "/approve") => {
            let user = get(&req.form, "user").unwrap_or("");
            let minutes = get(&req.form, "minutes")
                .filter(|m| !m.is_empty())
                .or_else(|| get(&req.form, "custom"))
                .and_then(|m| m.trim().parse().ok())
                .unwrap_or(0);
            Some(agent.approve(user, minutes))
        }
        ("POST", "/deny") => Some(agent.deny(get(&req.form, "user").unwrap_or(""))),
        ("POST", "/revoke") => Some(agent.revoke(get(&req.form, "user").unwrap_or(""))),
        _ => return respond(&stream, "404 Not Found", "", "<h1>Not found</h1>"),
    };
    if let Some(Reply::Error { message }) = &msg {
        return respond(
            &stream,
            "400 Bad Request",
            "",
            &format!(
                "<p>{}</p><p><a href=\"/?key={k}\">Back</a></p>",
                esc(message)
            ),
        );
    }
    if msg.is_some() {
        return respond(&stream, "303 See Other", &back, "");
    }
    respond(&stream, "200 OK", "", &page(agent, &k))
}

fn page(agent: &Agent, k: &str) -> String {
    let Reply::Status { pending, grants } = agent.status() else {
        unreachable!()
    };
    let mut h = String::from(
        "<!doctype html><html><head><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\">\
<title>Family Safety (test)</title><style>\
body{font-family:system-ui,sans-serif;max-width:40rem;margin:1rem auto;padding:0 1rem;color:#1d1d1f}\
.card{border:1px solid #ccc;border-radius:12px;padding:1rem;margin:1rem 0}\
button{font-size:1rem;padding:.6rem .9rem;margin:.2rem;border-radius:8px;border:1px solid #888;background:#f4f4f4}\
button.ok{background:#1a7f37;color:#fff;border-color:#1a7f37}button.no{background:#cf222e;color:#fff;border-color:#cf222e}\
input{font-size:1rem;width:5rem;padding:.5rem}.muted{color:#666}</style></head><body>\
<h1>Family Safety</h1><p class=muted>Test page for the login spike. Refreshes by itself.</p>",
    );
    h.push_str("<h2>Waiting for you</h2>");
    if pending.is_empty() {
        h.push_str("<p class=muted>Nobody is waiting.</p>");
    }
    for p in &pending {
        let u = esc(&p.user);
        h.push_str(&format!(
            "<div class=card><p><b>{u}</b> wants to use the computer <span class=muted>(waiting {}s, {})</span></p>\
<form method=post action=/approve><input type=hidden name=key value=\"{k}\"><input type=hidden name=user value=\"{u}\">",
            p.waiting_secs,
            esc(&p.service)
        ));
        for m in TIME_CHOICES_MIN {
            h.push_str(&format!(
                "<button class=ok name=minutes value={m}>{}</button>",
                label(m)
            ));
        }
        h.push_str(&format!(
            "</form><form method=post action=/approve><input type=hidden name=key value=\"{k}\"><input type=hidden name=user value=\"{u}\">\
<input name=custom type=number min=1 max={} placeholder=min required> <button class=ok>Custom</button></form>\
<form method=post action=/deny><input type=hidden name=key value=\"{k}\"><input type=hidden name=user value=\"{u}\">\
<button class=no>Not now</button></form></div>",
            lfs_proto::MAX_GRANT_MIN
        ));
    }
    h.push_str("<h2>Time left</h2>");
    if grants.is_empty() {
        h.push_str("<p class=muted>No one is using time right now.</p>");
    }
    for g in &grants {
        let u = esc(&g.user);
        h.push_str(&format!(
            "<div class=card><p><b>{u}</b>: {}m {:02}s left</p><form method=post action=/approve>\
<input type=hidden name=key value=\"{k}\"><input type=hidden name=user value=\"{u}\">\
<button name=minutes value=15>+15 min</button><button name=minutes value=30>+30 min</button><button name=minutes value=60>+1 hour</button></form>\
<form method=post action=/revoke><input type=hidden name=key value=\"{k}\"><input type=hidden name=user value=\"{u}\">\
<button class=no>End now</button></form></div>",
            g.remaining_secs / 60,
            g.remaining_secs % 60
        ));
    }
    h.push_str(
        "<script>setInterval(()=>{if(document.activeElement.tagName!=='INPUT')location.reload()},3000)</script></body></html>",
    );
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_forms() {
        let kv =
            parse_urlencoded("user=kid&minutes=&custom=45&x=a%20b+c&bad=%zz&end=%4&u=%\u{e9}x");
        assert_eq!(get(&kv, "user"), Some("kid"));
        assert_eq!(get(&kv, "minutes"), Some(""));
        assert_eq!(get(&kv, "custom"), Some("45"));
        assert_eq!(get(&kv, "x"), Some("a b c"));
        assert_eq!(get(&kv, "bad"), Some("%zz"));
        assert_eq!(get(&kv, "end"), Some("%4"));
        assert_eq!(get(&kv, "u"), Some("%\u{e9}x"));
    }

    #[test]
    fn escapes_html() {
        assert_eq!(
            esc("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }

    #[test]
    fn compares_keys() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "ab"));
    }
}
