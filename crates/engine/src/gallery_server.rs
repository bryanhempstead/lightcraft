//! LC-GALLERIES: LightCraft's own client-page server. Ported from Second Brain's gallery server
//! (`src/client.js` `startServer`, Bryan's own code) so a client's link opens with Second Brain
//! closed or not installed, on the same routes and with the same rules:
//!
//! | route | |
//! |---|---|
//! | `GET /g/<id>?k=<token>[&pw=][&c=<recipient>][&preview=1]` | the page (also `GET /<host-slug>?k=`) |
//! | `GET /api/g/<id>`, `POST …/select {selected}`, `POST …/arrange {order}`, `GET …/live`, `POST …/look {motion}` | what the page talks to |
//! | `GET /thumb/<id>/<name>` (500 px), `/prev/…` (1400), `/view/…` (1800) | resized JPEGs, cached |
//! | `GET /dl/<id>/<name>`, `GET /zip/<id>?which=all\|selected` | originals (need `allowDownload`) |
//! | `GET /vid/<id>/<name>`, `GET /og/<id>.jpg?k=` | films (ranged; refused without a `Range` when downloads are off), the link-preview picture |
//! | `GET /vthumb/<id>/<name>`, `/vprev/…` | a film's poster frame (JPEG, made with ffmpeg and cached) |
//! | `/pthumb /p /pf /proofs`, `POST …/order` | not served here: a clean 404 / 501 |
//!
//! Auth as before: the link key `?k=` (constant-time compare), the optional password `?pw=` (ten
//! wrong tries from one visitor and the gallery waits out ten minutes), an expired link answers
//! 410 / the expired page, `hold` shows the hold page and nothing else (every route, the picture
//! routes too). `preview=1` (the owner looking, honoured only from this Mac and never through a
//! proxy or tunnel) is never logged as a view and still sees a held gallery. Everything that arrives from the network is hostile: the head is capped, a
//! body is capped at 1 MB, a name is only ever a file directly in the gallery's folder (no path,
//! no dot files), the number of connections is bounded, and nothing here can panic a request into
//! the app.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::gallery_html as html;
use crate::gallery_media as media;
use crate::gallery_store::{Store, now_ms};

/// The port tried first; the next free one after it when it is taken.
pub const DEFAULT_PORT: u16 = 8798;
const PORTS_TRIED: u16 = 10;
/// Largest request body (a pick list is a few KB).
const MAX_BODY: usize = 1 << 20;
const MAX_HEAD: usize = 32 << 10;
/// Connections served at once.
const MAX_CONNECTIONS: usize = 96;
/// Connections one other machine may hold at once (a browser opens about six; this Mac and the
/// tunnel's proxy, which all clients share one address behind, are not counted).
const MAX_PER_PEER: usize = 24;
/// A request's head must arrive within this, or the connection is let go (a connection that sends
/// nothing must not hold one of the slots).
const HEAD_TIMEOUT: Duration = Duration::from_secs(5);
const PW_TRIES: u32 = 10;
const PW_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The same visitor opening the same gallery again within this is one visit.
const SAME_VISIT: Duration = Duration::from_secs(30 * 60);
const MOTIONS: [&str; 5] = ["turn", "offset", "mirror", "sway", "still"];
/// Words the first path segment can be that are routes, not a gallery's name.
const RESERVED: [&str; 14] = ["api", "dl", "g", "og", "p", "pf", "prev", "proofs", "thumb", "vid", "view", "vthumb", "vprev", "zip"];
/// How long a browser may keep a thumbnail or picture before asking again (it asks with its `ETag`).
const PIC_MAX_AGE: u32 = 600;
/// What a client page can open in its own viewer (served inline, not counted as a download).
const VIEW_EXT: [&str; 25] = [
    "pdf", "glb", "gltf", "stl", "obj", "3mf", "ply", "fbx", "dae", "mp3", "wav", "m4a", "aac", "flac", "ogg", "oga", "opus", "txt", "md", "csv",
    "tsv", "json", "log", "svg", "xml",
];

/// Where and how the server listens.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// First port to try (`0`: any free port).
    pub port: u16,
    /// Only this Mac (tests); otherwise every network interface, so a client on the LAN can open it.
    pub loopback: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig { port: DEFAULT_PORT, loopback: false }
    }
}

struct Shared {
    store: Store,
    /// `gallery|visitor` → (wrong passwords, first of them).
    fails: Mutex<HashMap<String, (u32, Instant)>>,
    /// `gallery|who|visitor` → last view.
    seen: Mutex<HashMap<String, Instant>>,
    active: AtomicUsize,
    /// Open connections per other machine.
    peers: Mutex<HashMap<IpAddr, usize>>,
    stop: AtomicBool,
}

/// One served connection's place: frees its slot (and its machine's) when it ends, however it ends.
struct Slot {
    sh: Arc<Shared>,
    peer: Option<IpAddr>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.sh.active.fetch_sub(1, Ordering::Relaxed);
        if let Some(ip) = self.peer {
            let mut m = self.sh.peers.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(n) = m.get_mut(&ip) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    m.remove(&ip);
                }
            }
        }
    }
}

/// Count one more connection from `ip` unless it holds `cap` already.
fn admit_peer(m: &mut HashMap<IpAddr, usize>, ip: IpAddr, cap: usize) -> bool {
    let n = m.entry(ip).or_insert(0);
    if *n >= cap {
        return false;
    }
    *n += 1;
    true
}

struct Handle {
    port: u16,
    shared: Arc<Shared>,
}

static SERVERS: Mutex<Option<HashMap<PathBuf, Arc<Handle>>>> = Mutex::new(None);

/// Start the page server for `store` (once per store folder) → the port it listens on. A second
/// call returns the running one.
pub fn ensure(store: &Store, cfg: &ServerConfig) -> Result<u16, String> {
    let mut all = SERVERS.lock().unwrap_or_else(PoisonError::into_inner);
    let all = all.get_or_insert_with(HashMap::new);
    if let Some(h) = all.get(store.dir()) {
        return Ok(h.port);
    }
    let ip: IpAddr = if cfg.loopback { Ipv4Addr::LOCALHOST.into() } else { Ipv4Addr::UNSPECIFIED.into() };
    let tries = if cfg.port == 0 { 1 } else { PORTS_TRIED };
    let mut last = String::new();
    let mut bound = None;
    for i in 0..tries {
        let port = cfg.port.saturating_add(i);
        match TcpListener::bind(SocketAddr::new(ip, port)) {
            Ok(l) => {
                bound = Some(l);
                break;
            }
            Err(e) => last = e.to_string(),
        }
    }
    let Some(listener) = bound else { return Err(format!("the gallery server couldn't open a port ({last})")) };
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let shared = Arc::new(Shared {
        store: store.clone(),
        fails: Mutex::new(HashMap::new()),
        seen: Mutex::new(HashMap::new()),
        active: AtomicUsize::new(0),
        peers: Mutex::new(HashMap::new()),
        stop: AtomicBool::new(false),
    });
    let sh = shared.clone();
    std::thread::Builder::new().name("gallery-server".into()).spawn(move || accept_loop(listener, sh)).map_err(|e| e.to_string())?;
    all.insert(store.dir().to_path_buf(), Arc::new(Handle { port, shared }));
    log::info!("galleries: page server for {} on port {port}", store.dir().display());
    Ok(port)
}

/// The port of the server running for this store folder, if one is.
pub fn port_of(dir: &Path) -> Option<u16> {
    SERVERS.lock().unwrap_or_else(PoisonError::into_inner).as_ref()?.get(dir).map(|h| h.port)
}

/// Stop the server of this store folder (tests; the app lets it run until it quits).
pub fn stop(dir: &Path) {
    let h = SERVERS.lock().unwrap_or_else(PoisonError::into_inner).as_mut().and_then(|m| m.remove(dir));
    if let Some(h) = h {
        h.shared.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, h.port)), Duration::from_millis(300));
    }
}

/// This Mac's address on the local network (what a phone on the same wifi can reach), else
/// `127.0.0.1`.
pub fn lan_ip() -> String {
    let guess = || -> Option<String> {
        let s = UdpSocket::bind("0.0.0.0:0").ok()?;
        // no packet is sent: connecting a UDP socket only picks the interface
        s.connect("192.0.2.1:9").ok()?;
        let ip = s.local_addr().ok()?.ip();
        (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string())
    };
    guess().unwrap_or_else(|| "127.0.0.1".into())
}

fn accept_loop(listener: TcpListener, sh: Arc<Shared>) {
    for conn in listener.incoming() {
        if sh.stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(stream) = conn else { continue };
        if sh.active.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
            sh.active.fetch_sub(1, Ordering::Relaxed);
            drop(stream);
            continue;
        }
        // one machine can't take every slot: another machine's connections are counted (this Mac and
        // a proxy on it are many people at once, so they aren't)
        let peer = stream.peer_addr().ok().map(|a| a.ip());
        let mine = stream.local_addr().ok().map(|a| a.ip());
        let counted = peer.filter(|ip| !ip.is_loopback() && Some(*ip) != mine);
        if let Some(ip) = counted
            && !admit_peer(&mut sh.peers.lock().unwrap_or_else(PoisonError::into_inner), ip, MAX_PER_PEER)
        {
            sh.active.fetch_sub(1, Ordering::Relaxed);
            drop(stream);
            continue;
        }
        let slot = Slot { sh: sh.clone(), peer: counted };
        // a failed spawn drops the closure and with it the slot, which gives its counts back
        let _ = std::thread::Builder::new().name("gallery-conn".into()).spawn(move || {
            let slot = slot;
            serve(stream, &slot.sh);
        });
    }
}

// ---------- reading a request

struct Req {
    method: String,
    parts: Vec<String>,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    peer: String,
    /// The request came from this Mac itself, not through a proxy or tunnel (the owner looking).
    local: bool,
}

impl Req {
    fn q(&self, k: &str) -> Option<&str> {
        self.query.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }
    fn has(&self, k: &str) -> bool {
        self.query.iter().any(|(a, _)| a == k)
    }
    fn h(&self, k: &str) -> Option<&str> {
        self.headers.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }
    fn part(&self, i: usize) -> &str {
        self.parts.get(i).map(String::as_str).unwrap_or("")
    }
}

/// Percent-decode (`+` as a space in a query); `None` when the result isn't UTF-8.
fn pct_decode(s: &str, plus: bool) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        match c {
            b'%' => {
                let hex = b.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
                i += 3;
            }
            b'+' if plus => {
                out.push(b' ');
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Read one request: `Err((status, why))` for what can't be answered normally.
fn read_request(stream: &mut TcpStream) -> Result<Req, (u16, &'static str)> {
    let peer_ip = stream.peer_addr().map(|a| a.ip()).ok();
    let peer = peer_ip.map_or_else(|| "?".into(), |ip| ip.to_string());
    let started = Instant::now();
    let mut buf: Vec<u8> = Vec::with_capacity(2048);
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Err((431, "request head too large"));
        }
        // the whole head within HEAD_TIMEOUT, however slowly it trickles in
        let left = HEAD_TIMEOUT.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Err((408, "too slow"));
        }
        let _ = stream.set_read_timeout(Some(left));
        match stream.read(&mut chunk) {
            Ok(0) => return Err((400, "no request")),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err((408, "too slow")),
            Err(_) => return Err((400, "no request")),
            Ok(n) => buf.extend_from_slice(chunk.get(..n).unwrap_or(&[])),
        }
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let head = String::from_utf8_lossy(buf.get(..head_end).unwrap_or(&[])).to_string();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut it = first.split_whitespace();
    let (method, target, version) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
    if !version.starts_with("HTTP/") || !target.starts_with('/') {
        return Err((400, "bad request"));
    }
    let headers: Vec<(String, String)> =
        lines.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))).take(100).collect();
    if headers.iter().any(|(k, _)| k == "transfer-encoding") {
        return Err((501, "chunked bodies aren't accepted"));
    }
    let len: usize = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    if len > MAX_BODY {
        return Err((413, "too large"));
    }
    let mut body: Vec<u8> = buf.get(head_end + 4..).unwrap_or(&[]).to_vec();
    while body.len() < len {
        if started.elapsed() > Duration::from_secs(60) {
            return Err((408, "too slow"));
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Err((400, "short body")),
            Ok(n) => body.extend_from_slice(chunk.get(..n).unwrap_or(&[])),
        }
    }
    body.truncate(len);
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut parts = Vec::new();
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        parts.push(pct_decode(seg, false).ok_or((400, "bad path"))?);
    }
    let mut q = Vec::new();
    for kv in query.split('&').filter(|s| !s.is_empty()).take(50) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        if let (Some(k), Some(v)) = (pct_decode(k, true), pct_decode(v, true)) {
            q.push((k, v));
        }
    }
    // the owner is on this Mac (loopback, or its own address on the network), not behind a proxy, and
    // reached it by one of its own names: a tunnel on this Mac connects from loopback too, but carries the
    // public hostname the client typed
    let mine = stream.local_addr().ok().map(|a| a.ip());
    let proxied = headers.iter().any(|(k, _)| {
        matches!(
            k.as_str(),
            "x-forwarded-for"
                | "forwarded"
                | "x-real-ip"
                | "cf-connecting-ip"
                | "true-client-ip"
                | "cf-ray"
                | "x-forwarded-host"
                | "x-forwarded-proto"
                | "cdn-loop"
                | "cf-visitor"
        )
    });
    let host = headers.iter().find(|(k, _)| k == "host").map(|(_, v)| v.as_str()).unwrap_or("");
    let local = !proxied && own_host(host, mine) && peer_ip.is_some_and(|ip| ip.is_loopback() || Some(ip) == mine);
    Ok(Req { method: method.to_string(), parts, query: q, headers, body, peer, local })
}

/// Whether a `Host` header names this Mac: `localhost`, `127.0.0.1`, `[::1]` or the address the connection
/// came in on (its LAN address), with or without a port. No `Host` at all is not the owner.
fn own_host(host: &str, mine: Option<IpAddr>) -> bool {
    let h = host.trim().to_ascii_lowercase();
    let name = match h.strip_prefix('[') {
        Some(rest) => rest.split_once(']').map_or(rest, |(a, _)| a).to_string(),
        None => h.split(':').next().unwrap_or("").to_string(),
    };
    matches!(name.as_str(), "localhost" | "127.0.0.1" | "::1") || name.parse::<IpAddr>().is_ok_and(|ip| Some(ip) == mine)
}

fn status_text(c: u16) -> &'static str {
    match c {
        200 => "OK",
        206 => "Partial Content",
        304 => "Not Modified",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        410 => "Gone",
        413 => "Payload Too Large",
        416 => "Range Not Satisfiable",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        _ => "Error",
    }
}

fn serve(mut stream: TcpStream, sh: &Shared) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));
    let _ = stream.set_nodelay(true);
    match read_request(&mut stream) {
        Ok(req) => {
            let mut c = Conn { sh, req: &req, out: &mut stream };
            // a request never takes the server down: an escaped panic is a 500 for that one client
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.route()));
            match r {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {} // the client went away
                Err(_) => {
                    let _ = c.send(500, "text/plain; charset=utf-8", b"error", &[]);
                }
            }
        }
        Err((code, why)) => {
            let _ = Conn::bare(&mut stream, code, why);
        }
    }
    let _ = stream.flush();
}

// ---------- answering

/// Constant-time string compare, for link keys and passwords that arrive in a URL.
fn const_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = (a.len() ^ b.len()) as u32;
    for i in 0..a.len().max(b.len()) {
        diff |= u32::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

fn s<'a>(g: &'a Value, k: &str) -> &'a str {
    g.get(k).and_then(Value::as_str).unwrap_or("")
}

fn names_of(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

fn is_hidden(g: &Value, name: &str) -> bool {
    g.get("hidden").and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x.as_str() == Some(name)))
}

fn shown(g: &Value, names: Vec<String>) -> Vec<String> {
    names.into_iter().filter(|n| !is_hidden(g, n)).collect()
}

fn expired(g: &Value) -> bool {
    let e = g.get("expires").and_then(Value::as_u64).unwrap_or(0);
    e > 0 && now_ms() > e
}

fn held(g: &Value) -> bool {
    g.get("hold").and_then(|h| h.get("on")).and_then(Value::as_bool).unwrap_or(false)
}

/// The name a gallery answers to in a link's path (`/<slug>?k=`).
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for c in s.chars() {
        let folded = fold(c);
        for ch in folded.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                out.push(ch.to_ascii_lowercase());
                last_dash = false;
            } else if !last_dash {
                out.push('-');
                last_dash = true;
            }
        }
    }
    out.trim_matches('-').chars().take(48).collect::<String>().trim_matches('-').to_string()
}

/// A letter without its accent (the common Latin ones), else itself.
pub(crate) fn fold(c: char) -> String {
    let t = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => "a",
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' => "A",
        'ç' | 'ć' | 'č' => "c",
        'Ç' | 'Ć' | 'Č' => "C",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => "e",
        'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ę' | 'Ě' => "E",
        'ì' | 'í' | 'î' | 'ï' | 'ī' => "i",
        'Ì' | 'Í' | 'Î' | 'Ï' | 'Ī' => "I",
        'ñ' | 'ń' | 'ň' => "n",
        'Ñ' | 'Ń' | 'Ň' => "N",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => "o",
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' => "O",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' => "u",
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ū' | 'Ů' => "U",
        'ý' | 'ÿ' => "y",
        'Ý' | 'Ÿ' => "Y",
        'š' | 'ś' => "s",
        'Š' | 'Ś' => "S",
        'ž' | 'ź' | 'ż' => "z",
        'Ž' | 'Ź' | 'Ż' => "Z",
        'ß' => "ss",
        _ => return c.to_string(),
    };
    t.to_string()
}

/// What a gallery is called in an address: its `host` (frozen when it was made), else its name.
pub fn host_for(g: &Value) -> String {
    let h = s(g, "host");
    if !h.is_empty() {
        return h.to_string();
    }
    let slug = slugify(s(g, "name"));
    if slug.is_empty() { s(g, "id").to_string() } else { slug }
}

enum Pw {
    Ok,
    Bad,
    Locked,
}

struct Conn<'a> {
    sh: &'a Shared,
    req: &'a Req,
    out: &'a mut TcpStream,
}

impl Conn<'_> {
    /// An error answer before a request was understood.
    fn bare(out: &mut TcpStream, code: u16, why: &str) -> std::io::Result<()> {
        let head = format!(
            "HTTP/1.1 {code} {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n",
            status_text(code),
            why.len()
        );
        out.write_all(head.as_bytes())?;
        out.write_all(why.as_bytes())
    }

    fn head(&mut self, code: u16, ctype: &str, len: u64, extra: &[(&str, String)]) -> std::io::Result<()> {
        let mut h = format!(
            "HTTP/1.1 {code} {}\r\nContent-Type: {ctype}\r\nContent-Length: {len}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n",
            status_text(code)
        );
        for (k, v) in extra {
            // a header value never carries a line break, whatever a file or gallery name holds
            h.push_str(&format!("{k}: {}\r\n", v.replace(['\r', '\n'], " ")));
        }
        h.push_str("\r\n");
        self.out.write_all(h.as_bytes())
    }

    /// A HEAD request is answered like the GET (same head, same length) without the body.
    fn head_only(&self) -> bool {
        self.req.method == "HEAD"
    }

    /// The owner looking at their own gallery (`preview=1` from this Mac, not through a proxy).
    fn owner_preview(&self) -> bool {
        self.req.local && self.req.q("preview") == Some("1")
    }

    /// Whether this request is a client's: it is logged (a view, a download), the owner's look and a
    /// HEAD aren't.
    fn counts(&self) -> bool {
        !self.head_only() && !self.owner_preview()
    }

    fn send(&mut self, code: u16, ctype: &str, body: &[u8], extra: &[(&str, String)]) -> std::io::Result<()> {
        self.head(code, ctype, body.len() as u64, extra)?;
        if self.head_only() {
            return Ok(());
        }
        self.out.write_all(body)
    }

    fn text(&mut self, code: u16, body: &str) -> std::io::Result<()> {
        self.send(code, "text/plain; charset=utf-8", body.as_bytes(), &[])
    }

    fn page(&mut self, code: u16, body: &str, no_store: bool) -> std::io::Result<()> {
        let extra: Vec<(&str, String)> = if no_store { vec![("Cache-Control", "no-store".into())] } else { vec![] };
        self.send(code, "text/html; charset=utf-8", body.as_bytes(), &extra)
    }

    fn json(&mut self, code: u16, v: &Value) -> std::io::Result<()> {
        self.send(code, "application/json", v.to_string().as_bytes(), &[])
    }

    /// A file, whole or the range asked for (a film is streamed in pieces).
    fn file(&mut self, path: &Path, ctype: Option<&str>, attach: Option<&str>) -> std::io::Result<()> {
        self.file_ex(path, ctype, attach, false)
    }

    /// [`Self::file`]; `cache`: a picture the browser may keep for a while and re-ask for by its `ETag`.
    fn file_ex(&mut self, path: &Path, ctype: Option<&str>, attach: Option<&str>, cache: bool) -> std::io::Result<()> {
        let Ok((mut f, len)) = media::open_len(path) else { return self.text(404, "not found") };
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let ctype = ctype.unwrap_or_else(|| media::mime_of(&name));
        let mut extra: Vec<(&str, String)> = Vec::new();
        if let Some(a) = attach {
            extra.push(("Content-Disposition", media::attachment_header(a)));
        }
        // an SVG can carry script: shown from this address it runs in a sandbox, with no access to the page's origin
        if ctype.starts_with("image/svg") {
            extra.push(("Content-Security-Policy", "sandbox".into()));
        }
        if cache {
            let stamp = f.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            extra.push(("Cache-Control", format!("private, max-age={PIC_MAX_AGE}")));
            if let Some(d) = stamp {
                let etag = format!("\"{len:x}-{:x}\"", d.as_millis());
                extra.push(("ETag", etag.clone()));
                let same = self.req.h("if-none-match").is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"));
                if same && self.req.h("range").is_none() {
                    return self.head(304, ctype, 0, &extra);
                }
            }
        }
        extra.push(("Accept-Ranges", "bytes".into()));
        let range = self.req.h("range").and_then(|r| r.strip_prefix("bytes=")).map(str::to_string);
        let (code, start, end) = match range.as_deref().and_then(|r| r.split_once('-')) {
            Some((a, b)) => {
                let (a, b) = (a.trim(), b.trim());
                let parsed: Option<(u64, u64)> = match (a.is_empty(), b.is_empty()) {
                    (false, _) => {
                        a.parse::<u64>().ok().map(|s| (s, b.parse::<u64>().ok().map_or(len.saturating_sub(1), |e| e.min(len.saturating_sub(1)))))
                    }
                    (true, false) => b.parse::<u64>().ok().map(|n| (len.saturating_sub(n), len.saturating_sub(1))),
                    (true, true) => None,
                };
                match parsed {
                    Some((s0, e0)) if s0 <= e0 && s0 < len => {
                        extra.push(("Content-Range", format!("bytes {s0}-{e0}/{len}")));
                        (206, s0, e0)
                    }
                    Some(_) => {
                        extra.push(("Content-Range", format!("bytes */{len}")));
                        return self.send(416, "text/plain; charset=utf-8", b"", &extra);
                    }
                    None => (200, 0, len.saturating_sub(1)),
                }
            }
            None => (200, 0, len.saturating_sub(1)),
        };
        let n = if len == 0 { 0 } else { end - start + 1 };
        self.head(code, ctype, n, &extra)?;
        if self.head_only() {
            return Ok(());
        }
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(start))?;
        let mut left = n;
        let mut chunk = vec![0u8; 64 * 1024];
        while left > 0 {
            let want = chunk.len().min(left as usize);
            let got = f.read(chunk.get_mut(..want).unwrap_or(&mut []))?;
            if got == 0 {
                break;
            }
            self.out.write_all(chunk.get(..got).unwrap_or(&[]))?;
            left -= got as u64;
        }
        Ok(())
    }

    // ----- the gallery

    fn gallery(&self, id: &str) -> Option<Value> {
        if id.is_empty() || id.len() > 100 {
            return None;
        }
        let mut g = self.sh.store.get(id).ok().flatten()?;
        let folder = media::live_folder(s(&g, "folder"));
        if let Some(o) = g.as_object_mut() {
            o.insert("folder".into(), Value::from(folder));
        }
        Some(g)
    }

    fn pw_check(&self, g: &Value, pw: Option<&str>) -> Pw {
        let want = s(g, "password");
        if want.is_empty() {
            return Pw::Ok;
        }
        // the visitor is who the connection is: a header here could be forged to dodge the lockout
        let key = format!("{}|{}", s(g, "id"), self.req.peer);
        let mut fails = self.sh.fails.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if fails.get(&key).is_some_and(|(_, at)| now.duration_since(*at) > PW_WINDOW) {
            fails.remove(&key);
        }
        let n = fails.get(&key).map_or(0, |(n, _)| *n);
        if n >= PW_TRIES {
            return Pw::Locked;
        }
        match pw.filter(|p| !p.is_empty()) {
            Some(p) if const_eq(p, want) => {
                fails.remove(&key);
                Pw::Ok
            }
            Some(_) => {
                if fails.len() > 5000 {
                    fails.retain(|_, (_, at)| now.duration_since(*at) <= PW_WINDOW);
                }
                let first = fails.get(&key).map_or(now, |(_, at)| *at);
                fails.insert(key, (n + 1, first));
                Pw::Bad
            }
            // no password at all is the login page asking, not a guess
            None => Pw::Bad,
        }
    }

    fn who_is(g: &Value, c: Option<&str>) -> String {
        let Some(c) = c.filter(|c| !c.is_empty()) else { return "Guest".into() };
        g.get("recipients")
            .and_then(Value::as_array)
            .and_then(|a| a.iter().find(|r| s(r, "id") == c))
            .map(|r| {
                let n = if s(r, "name").is_empty() { s(r, "email") } else { s(r, "name") };
                if n.is_empty() { "Client".to_string() } else { n.to_string() }
            })
            .unwrap_or_else(|| "Guest".into())
    }

    fn log_view(&self, g: &Value, who: &str) {
        if self.head_only() {
            return;
        }
        let key = format!("{}|{who}|{}", s(g, "id"), self.req.peer);
        {
            let mut seen = self.sh.seen.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            if seen.get(&key).is_some_and(|t| now.duration_since(*t) < SAME_VISIT) {
                return;
            }
            if seen.len() > 5000 {
                seen.retain(|_, t| now.duration_since(*t) < SAME_VISIT);
            }
            seen.insert(key, now);
        }
        self.sh.store.log_event(s(g, "id"), json!({"kind": "view", "who": who}));
    }

    /// The address the client reached us at, for the link-preview tags (a hostname's characters only).
    fn base(&self) -> String {
        let host: String =
            self.req.h("host").unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_')).collect();
        if host.is_empty() { String::new() } else { format!("http://{host}") }
    }

    // ----- routing

    fn route(&mut self) -> std::io::Result<()> {
        if !matches!(self.req.method.as_str(), "GET" | "HEAD" | "POST") {
            return self.text(405, "method not allowed");
        }
        let first = self.req.part(0).to_string();
        // a gallery by its name in the path: /<name>?k=… (Second Brain's links look like this)
        let mut parts: Vec<String> = self.req.parts.clone();
        if parts.len() == 1 && !RESERVED.contains(&first.as_str()) {
            let want = slugify(&first);
            let found = self.sh.store.list().ok().and_then(|all| {
                all.into_iter().find(|g| {
                    host_for(g) == want
                        || g.get("hostAliases").and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x.as_str() == Some(want.as_str())))
                })
            });
            // only with the right key: a name with a wrong or missing key answers exactly as a name that
            // isn't a gallery does (the 403 below), so a slug can't be used to learn a gallery exists
            if let Some(g) = found.filter(|g| self.req.q("k").is_some_and(|k| const_eq(k, s(g, "token")))) {
                parts = vec!["g".into(), s(&g, "id").to_string()];
            }
        }
        let p = |i: usize| parts.get(i).map(String::as_str).unwrap_or("");
        let k = self.req.q("k");
        let pw = self.req.q("pw");
        match p(0) {
            "og" => return self.og(p(1).trim_end_matches(".jpg"), k),
            "g" => return self.gallery_page(p(1), k, pw),
            "api" if p(1) == "g" => return self.api(p(2), p(3), k, pw),
            "api" => return self.text(404, "not found"),
            _ => {}
        }
        // every other route: /<route>/<id>/<name…>. A gallery that isn't there and a key that doesn't
        // fit answer the same, so a link key is the only way to learn a gallery exists.
        let id = p(1);
        let Some(g) = self.gallery(id).filter(|g| k.is_some_and(|k| const_eq(k, s(g, "token")))) else { return self.text(403, "forbidden") };
        if expired(&g) {
            return self.text(410, "gallery expired");
        }
        // hold: only the hold page is served, not one picture of the album (the owner's own look excepted)
        if held(&g) && !self.owner_preview() {
            return self.text(403, "this gallery is on hold");
        }
        if !matches!(self.pw_check(&g, pw), Pw::Ok) {
            return self.text(403, "forbidden");
        }
        let folder = s(&g, "folder").to_string();
        let cache = self.sh.store.cache_dir(id);
        match p(0) {
            "thumb" | "prev" | "view" => {
                let name = p(2);
                let Some(orig) = media::safe_photo(&folder, name).filter(|_| !is_hidden(&g, name)) else { return self.text(404, "not found") };
                // a GIF is sent as it is, so it plays: viewing it is not a download and needs no download rights
                if p(0) == "view" && media::ext_of(name) == "gif" {
                    return self.file_ex(&orig, None, None, true);
                }
                let px = match p(0) {
                    "thumb" => 500,
                    "prev" => 1400,
                    _ => 1800,
                };
                match media::cached_jpeg(&cache, &folder, name, px) {
                    Ok(f) => self.file_ex(&f, Some("image/jpeg"), None, true),
                    Err(e) => {
                        log::debug!("galleries: no resize of {name}: {e}");
                        // a picture we can't decode and the browser can (AVIF) is sent as it is; anything else
                        // that won't decode (damaged, empty, HEIC without macOS) has no picture: the page draws its placeholder
                        if media::ext_of(name) == "avif" && media::looks_like_avif(&orig) {
                            self.file_ex(&orig, None, None, true)
                        } else {
                            self.text(404, "not found")
                        }
                    }
                }
            }
            "vthumb" | "vprev" => {
                let name = p(2);
                if is_hidden(&g, name) {
                    return self.text(404, "not found");
                }
                match media::cached_poster(&cache, &folder, name, if p(0) == "vthumb" { 500 } else { 1000 }) {
                    Ok(f) => self.file_ex(&f, Some("image/jpeg"), None, true),
                    Err(e) => {
                        log::debug!("galleries: no poster of {name}: {e}");
                        self.text(404, "not available")
                    }
                }
            }
            "vid" => {
                let name = p(2);
                match media::safe_any(&folder, name) {
                    Some(f) if media::is_video(name) && !is_hidden(&g, name) => {
                        // streaming to watch is always fine; a plain whole-file request (no `Range`: what a
                        // download link or a script sends, where every video element asks in ranges) is a download
                        if g.get("allowDownload").and_then(Value::as_bool) != Some(true) && self.req.h("range").is_none() {
                            return self.text(403, "downloads disabled");
                        }
                        self.file(&f, None, None)
                    }
                    _ => self.text(404, "not found"),
                }
            }
            "dl" => {
                let name = p(2);
                let Some(f) = media::safe_any(&folder, name) else { return self.text(404, "not found") };
                if is_hidden(&g, name) {
                    return self.text(404, "not found");
                }
                // view=1: shown in the page's viewer (a PDF…): inline, so it works with downloads off
                if self.req.q("view") == Some("1") && VIEW_EXT.contains(&media::ext_of(name).as_str()) {
                    return self.file(&f, None, None);
                }
                if g.get("allowDownload").and_then(Value::as_bool) != Some(true) {
                    return self.text(403, "downloads disabled");
                }
                if self.counts() {
                    let who = Self::who_is(&g, self.req.q("c"));
                    self.sh.store.log_event(id, json!({"kind": "download", "who": who, "what": name, "count": 1}));
                }
                self.file(&f, None, Some(name))
            }
            "zip" => self.zip(&g, id),
            "pthumb" | "pf" | "p" | "proofs" => self.text(404, "not available here"),
            _ => self.text(404, "not found"),
        }
    }

    /// The link-preview picture: the cover, else the first photo, resized. It needs the link key (the
    /// page's own tags carry it) and a gallery that is public: one with a password, on hold or expired
    /// has no picture here.
    fn og(&mut self, id: &str, k: Option<&str>) -> std::io::Result<()> {
        let Some(g) =
            self.gallery(id).filter(|g| k.is_some_and(|k| const_eq(k, s(g, "token"))) && !expired(g) && !held(g) && s(g, "password").is_empty())
        else {
            return self.text(404, "no preview");
        };
        let folder = s(&g, "folder").to_string();
        let mut name = s(&g, "cover").to_string();
        if name.is_empty() || is_hidden(&g, &name) || media::safe_photo(&folder, &name).is_none() {
            name = shown(&g, media::scan_photos(&folder)).into_iter().find(|n| !n.to_lowercase().ends_with(".gif")).unwrap_or_default();
        }
        if name.is_empty() {
            return self.text(404, "no preview");
        }
        match media::cached_jpeg(&self.sh.store.cache_dir(id), &folder, &name, 1200) {
            Ok(f) => self.file_ex(&f, Some("image/jpeg"), None, true),
            Err(_) => self.text(404, "no preview"),
        }
    }

    fn gallery_page(&mut self, id: &str, k: Option<&str>, pw: Option<&str>) -> std::io::Result<()> {
        // no such gallery and a wrong key look the same
        let Some(g) = self.gallery(id).filter(|g| k.is_some_and(|k| const_eq(k, s(g, "token")))) else { return self.text(404, "gallery not found") };
        if expired(&g) {
            return self.page(200, html::expired_page(), false);
        }
        // hold: the link stays, the album doesn't show (his own preview, from this Mac, still sees it)
        if held(&g) && !self.owner_preview() {
            return self.page(200, &html::hold_page(&g), true);
        }
        // a recipient id, nothing else
        let c = self
            .req
            .q("c")
            .filter(|c| !c.is_empty() && c.len() <= 32 && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
            .unwrap_or("");
        if !s(&g, "password").is_empty() {
            match self.pw_check(&g, pw) {
                Pw::Locked => return self.text(429, "too many wrong passwords - try again in a few minutes"),
                Pw::Bad => return self.page(200, &html::login_page(&g, self.req.has("pw"), c, self.req.q("preview") == Some("1")), false),
                Pw::Ok => {}
            }
        }
        if self.counts() {
            let who = Self::who_is(&g, self.req.q("c"));
            self.log_view(&g, &who);
        }
        self.page(200, &html::gallery_page(&g, c, &self.base()), false)
    }

    /// `/api/g/<id>[/select|arrange|look|live|order]`.
    fn api(&mut self, id: &str, what: &str, k: Option<&str>, pw: Option<&str>) -> std::io::Result<()> {
        let Some(g) = self.gallery(id).filter(|g| k.is_some_and(|k| const_eq(k, s(g, "token")))) else { return self.text(403, "forbidden") };
        if expired(&g) {
            return self.text(410, "gallery expired");
        }
        if held(&g) && !self.owner_preview() {
            return self.text(403, "this gallery is on hold");
        }
        if !matches!(self.pw_check(&g, pw), Pw::Ok) {
            return self.text(403, "forbidden");
        }
        let folder = s(&g, "folder").to_string();
        let post = self.req.method == "POST";
        let ok = json!({"ok": true});
        match what {
            "select" if post => {
                // a body that isn't a pick list changes nothing (it must not read as "no hearts")
                let j: Value = serde_json::from_slice(&self.req.body).unwrap_or(Value::Null);
                if !j.get("selected").is_some_and(Value::is_array) {
                    return self.json(400, &json!({"ok": false, "error": "expected {\"selected\": [names]}"}));
                }
                // these names are written back into every later page, so only the names of real, shown photos
                // in this gallery are kept, never client text (a hidden photo can't be hearted)
                let real: HashSet<String> = media::scan_photos(&folder).into_iter().filter(|n| !is_hidden(&g, n)).collect();
                let mut seen = HashSet::new();
                let picks: Vec<String> = names_of(j.get("selected")).into_iter().filter(|n| real.contains(n) && seen.insert(n.clone())).collect();
                // an unreadable folder must not wipe their hearts
                if !real.is_empty() {
                    let _ = self.sh.store.update(id, |m| {
                        m.insert("selected".into(), json!(picks));
                    });
                }
                self.json(200, &ok)
            }
            "arrange" if post => {
                let j: Value = serde_json::from_slice(&self.req.body).unwrap_or(Value::Null);
                let real: HashSet<String> = media::scan_photos(&folder).into_iter().chain(media::scan_videos(&folder)).chain(media::scan_files(&folder)).collect();
                let mut seen = HashSet::new();
                let order: Vec<String> = names_of(j.get("order")).into_iter().filter(|n| real.contains(n) && seen.insert(n.clone())).collect();
                if !real.is_empty() && !order.is_empty() {
                    let _ = self.sh.store.update(id, |m| {
                        m.insert("arrange".into(), json!(order));
                        m.insert("arrangeAt".into(), json!(now_ms()));
                    });
                }
                self.json(200, &ok)
            }
            "look" if post => {
                let j: Value = serde_json::from_slice(&self.req.body).unwrap_or(Value::Null);
                if let Some(m) = j.get("motion").and_then(Value::as_str).filter(|m| MOTIONS.contains(m)) {
                    let m = m.to_string();
                    let _ = self.sh.store.update(id, |r| {
                        r.insert("proofMotion".into(), json!(m));
                    });
                }
                self.json(200, &ok)
            }
            "live" => self.json(200, &json!({"arrange": g.get("arrange").cloned().unwrap_or(json!([])), "motion": if s(&g, "proofMotion").is_empty() { "turn" } else { s(&g, "proofMotion") }})),
            "order" => self.json(501, &json!({"ok": false, "error": "print orders aren't taken here yet"})),
            "" => {
                let photos = shown(&g, media::scan_photos(&folder));
                let videos = shown(&g, media::scan_videos(&folder));
                let files = shown(&g, media::scan_files(&folder));
                let dims = media::dims_for(&self.sh.store.cache_dir(id), &folder, &photos);
                let v = json!({
                    "proof": null, "proofs": [],
                    "name": g.get("name"), "clientName": g.get("clientName"),
                    "photos": photos, "dims": dims, "show": "", "videos": videos, "files": files,
                    "selected": g.get("selected").cloned().unwrap_or(json!([])),
                    "layout": if s(&g, "layout").is_empty() { "classic" } else { s(&g, "layout") },
                    "arrange": g.get("arrange").cloned().unwrap_or(json!([])),
                    "motion": if s(&g, "proofMotion").is_empty() { "turn" } else { s(&g, "proofMotion") },
                    "highlights": g.get("highlights").cloned().unwrap_or(json!([])),
                    "sizes": g.get("sizes").cloned().unwrap_or(json!({})),
                    "proofPlace": if s(&g, "proofPlace").is_empty() { "side" } else { s(&g, "proofPlace") },
                    // the print shop isn't served here yet: the page doesn't offer one it can't fill
                    "allowPrints": false, "catalog": [],
                });
                self.json(200, &v)
            }
            _ => self.text(404, "not found"),
        }
    }

    fn zip(&mut self, g: &Value, id: &str) -> std::io::Result<()> {
        if g.get("allowDownload").and_then(Value::as_bool) != Some(true) {
            return self.text(403, "downloads disabled");
        }
        let folder = s(g, "folder").to_string();
        // "all" is the photos and the films; "selected" is the client's favourites, checked against real files
        let all: Vec<String> = shown(g, media::scan_photos(&folder)).into_iter().chain(shown(g, media::scan_videos(&folder))).collect();
        let allset: HashSet<&String> = all.iter().collect();
        let selected = self.req.q("which") == Some("selected");
        let names: Vec<String> =
            if selected { names_of(g.get("selected")).into_iter().filter(|n| allset.contains(n)).collect() } else { all.clone() };
        let plan = match media::ZipPlan::new(&folder, &names) {
            Ok(p) => p,
            Err(e) => return self.text(if e.starts_with("nothing") { 404 } else { 413 }, &e),
        };
        if self.counts() {
            let who = Self::who_is(g, self.req.q("c"));
            self.sh.store.log_event(
                id,
                json!({"kind": "download", "who": who, "what": if selected { "favorites" } else { "whole gallery" }, "count": names.len(), "names": names.iter().take(20).collect::<Vec<_>>()}),
            );
        }
        let base = if s(g, "name").trim().is_empty() { "gallery" } else { s(g, "name").trim() };
        self.head(200, "application/zip", plan.total_len(), &[("Content-Disposition", media::attachment_header(&format!("{base}.zip")))])?;
        if self.head_only() {
            return Ok(());
        }
        plan.write_to(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_match_second_brains() {
        assert_eq!(slugify("Courtney & Jason — Wedding Samples!"), "courtney-jason-wedding-samples");
        assert_eq!(slugify("  Zoë  Wu "), "zoe-wu");
        assert_eq!(slugify("***"), "");
        assert_eq!(slugify(&"a".repeat(80)).len(), 48);
    }

    #[test]
    fn one_machine_is_held_to_its_share_of_the_connections() {
        let mut m = HashMap::new();
        let (a, b): (IpAddr, IpAddr) = ("192.168.1.5".parse().unwrap(), "192.168.1.6".parse().unwrap());
        assert!((0..MAX_PER_PEER).all(|_| admit_peer(&mut m, a, MAX_PER_PEER)));
        assert!(!admit_peer(&mut m, a, MAX_PER_PEER), "the next one from the same machine is refused");
        assert!(admit_peer(&mut m, b, MAX_PER_PEER), "another machine is not");
    }

    #[test]
    fn only_this_macs_own_names_are_the_owners() {
        let lan: Option<IpAddr> = "192.168.1.5".parse().ok();
        for h in ["localhost", "localhost:8898", "LOCALHOST", "127.0.0.1", "127.0.0.1:8898", "[::1]", "[::1]:8898", "192.168.1.5:8898", "192.168.1.5"] {
            assert!(own_host(h, lan), "{h}");
        }
        for h in ["", "brain.example.com", "brain.example.com:443", "192.168.1.6", "localhost.evil.com", "127.0.0.1.evil.com", "evil.com:127.0.0.1"] {
            assert!(!own_host(h, lan), "{h}");
        }
        assert!(!own_host("192.168.1.5", None));
    }

    #[test]
    fn constant_time_compare_and_decoding() {
        assert!(const_eq("abc", "abc"));
        assert!(!const_eq("abc", "abd") && !const_eq("abc", "ab") && !const_eq("", "a"));
        assert_eq!(pct_decode("a%20b+c", true).as_deref(), Some("a b c"));
        assert_eq!(pct_decode("a%20b+c", false).as_deref(), Some("a b+c"));
        assert_eq!(pct_decode("%zz", false), None);
        assert_eq!(pct_decode("%ff", false), None, "not UTF-8");
        assert_eq!(pct_decode("%", false), None);
    }
}
