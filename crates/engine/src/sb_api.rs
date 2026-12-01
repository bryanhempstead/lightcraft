//! Second Brain's local JSON API, kept for ONE thing: telling a running Second Brain to take
//! LightCraft's queued pipeline requests ([`crate::sb_pipeline::nudge`]). Galleries no longer use
//! it: LightCraft owns its galleries and serves them itself ([`crate::gallery_store`],
//! [`crate::gallery_server`], `docs/galleries.md`).
//!
//! Second Brain writes `<userData>/gallery-api.json` (`{port, token}`, mode 0600) when it runs;
//! [`Api`] reads it and speaks plain HTTP/1.1 to `127.0.0.1:<port>` with the bearer token.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

/// The discovery file Second Brain writes in its userData folder.
pub const DISCOVERY_FILE: &str = "gallery-api.json";
/// Largest API reply read.
const MAX_REPLY: u64 = 64 << 20;

// ---------- finding Second Brain

/// Second Brain's userData folder: `dir` when set (tests, `LIGHTCRAFT_SECOND_BRAIN_DIR`), else
/// `~/Library/Application Support/second-brain`.
pub fn sb_dir(dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(d) = dir {
        return Some(d.to_path_buf());
    }
    if let Some(d) = std::env::var_os("LIGHTCRAFT_SECOND_BRAIN_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join("Library").join("Application Support").join("second-brain"))
}

/// Errors talking to Second Brain.
#[derive(Clone, Debug, PartialEq)]
pub enum ApiError {
    /// Not running (no discovery file, or nothing listening on its port).
    Offline(String),
    /// It answered with an error.
    Failed(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Offline(why) => write!(f, "Second Brain isn't running ({why})"),
            ApiError::Failed(why) => write!(f, "{why}"),
        }
    }
}

/// Second Brain's local API: where it listens and its token.
#[derive(Clone, PartialEq, Eq)]
pub struct Api {
    pub port: u16,
    token: String,
    /// How long one request may take (publishing copies a whole gallery to LOT48).
    pub timeout: Duration,
}

impl std::fmt::Debug for Api {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Api {{ port: {} }}", self.port)
    }
}

/// A raw reply: status, content type, body.
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl Api {
    pub fn new(port: u16, token: &str) -> Api {
        Api { port, token: token.to_string(), timeout: Duration::from_secs(20) }
    }

    /// Read `<dir>/gallery-api.json` → the API (not yet checked to be up: [`Api::ping`]).
    pub fn discover(dir: &Path) -> Result<Api, ApiError> {
        let file = dir.join(DISCOVERY_FILE);
        let bytes = crate::gallery_store::read_capped(&file).map_err(|_| ApiError::Offline(format!("no {}", file.display())))?;
        let v: Value = serde_json::from_slice(&bytes).map_err(|e| ApiError::Offline(format!("{} is not JSON: {e}", file.display())))?;
        let port = v.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
        let token =
            v.get("token").and_then(Value::as_str).filter(|t| !t.is_empty() && t.len() <= 256 && t.chars().all(|c| c.is_ascii_alphanumeric()));
        match (port, token) {
            (Some(port), Some(token)) => Ok(Api::new(port, token)),
            _ => Err(ApiError::Offline(format!("{} has no port / token", file.display()))),
        }
    }

    /// One HTTP/1.1 request to `127.0.0.1:<port>` → the raw reply.
    pub fn raw(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply, ApiError> {
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(800))
            .map_err(|e| ApiError::Offline(format!("nothing on port {}: {e}", self.port)))?;
        let _ = s.set_read_timeout(Some(self.timeout));
        let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nAccept: application/json\r\nConnection: close\r\n",
            self.port, self.token
        );
        if body.is_some() {
            req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).map_err(|e| ApiError::Offline(format!("send failed: {e}")))?;
        let mut buf = Vec::new();
        (&mut s).take(MAX_REPLY + 1).read_to_end(&mut buf).map_err(|e| ApiError::Failed(format!("no answer from Second Brain: {e}")))?;
        if buf.len() as u64 > MAX_REPLY {
            return Err(ApiError::Failed("Second Brain's answer is too large".into()));
        }
        parse_reply(&buf).ok_or_else(|| ApiError::Failed("Second Brain's answer isn't HTTP".into()))
    }

    /// A JSON request → the JSON answer (`{ok: false, error}` answers are errors).
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, ApiError> {
        let r = self.raw(method, path, body)?;
        let v: Value = serde_json::from_slice(&r.body).map_err(|_| ApiError::Failed(format!("Second Brain answered {} without JSON", r.status)))?;
        if r.status == 401 {
            return Err(ApiError::Offline("its token changed — reopen the tab".into()));
        }
        if !(200..300).contains(&r.status) || v.get("ok").and_then(Value::as_bool) == Some(false) {
            let why = v.get("error").and_then(Value::as_str).unwrap_or("failed");
            return Err(ApiError::Failed(why.to_string()));
        }
        Ok(v)
    }

    pub fn get(&self, path: &str) -> Result<Value, ApiError> {
        self.call("GET", path, None)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        self.call("POST", path, Some(body))
    }

    /// Is it up (`/v1/ping`)?
    pub fn ping(&self) -> Result<(), ApiError> {
        let v = self.get("/v1/ping")?;
        if v.get("app").and_then(Value::as_str) == Some("second-brain") {
            Ok(())
        } else {
            Err(ApiError::Offline("something else answers on its port".into()))
        }
    }
}

fn parse_reply(buf: &[u8]) -> Option<Reply> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(buf.get(..end)?).ok()?;
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mut content_type = String::new();
    let mut chunked = false;
    let mut length: Option<usize> = None;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        match k.as_str() {
            "content-type" => content_type = v.to_ascii_lowercase(),
            "transfer-encoding" => chunked = v.to_ascii_lowercase().contains("chunked"),
            "content-length" => length = v.parse().ok(),
            _ => {}
        }
    }
    let rest = buf.get(end + 4..)?;
    let body = if chunked {
        dechunk(rest)?
    } else {
        match length {
            Some(n) => rest.get(..n.min(rest.len()))?.to_vec(),
            None => rest.to_vec(),
        }
    };
    Some(Reply { status, content_type, body })
}

fn dechunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for _ in 0..1_000_000 {
        let nl = b.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(b.get(..nl)?).ok()?.split(';').next()?.trim().to_string();
        let n = usize::from_str_radix(&size, 16).ok()?;
        b = b.get(nl + 2..)?;
        if n == 0 {
            return Some(out);
        }
        out.extend_from_slice(b.get(..n)?);
        b = b.get(n.checked_add(2)?..).unwrap_or(&[]);
    }
    None
}

/// The API when Second Brain is up, else why not.
pub fn connect(dir: Option<&Path>) -> Result<Api, ApiError> {
    let dir = sb_dir(dir).ok_or_else(|| ApiError::Offline("no home folder".into()))?;
    let api = Api::discover(&dir)?;
    api.ping()?;
    Ok(api)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_parse_plain_chunked_and_junk() {
        let r = parse_reply(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}").unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, b"{\"ok\":true}".as_slice()));
        let r = parse_reply(b"HTTP/1.1 422 X\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"ok\r\n6\r\n\":true\r\n1\r\n}\r\n0\r\n\r\n").unwrap();
        assert_eq!((r.status, r.body.as_slice()), (422, b"{\"ok\":true}".as_slice()));
        assert!(parse_reply(b"garbage").is_none());
        assert!(parse_reply(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n").is_none());
        // a length past the end is cut at the end, never a panic
        assert_eq!(parse_reply(b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\nab").unwrap().body, b"ab");
    }

    #[test]
    fn discovery_needs_a_port_and_a_clean_token() {
        let dir = std::env::temp_dir().join(format!("lc-sbapi-disc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(matches!(Api::discover(&dir), Err(ApiError::Offline(_))));
        std::fs::write(dir.join(DISCOVERY_FILE), "{not json").unwrap();
        assert!(matches!(Api::discover(&dir), Err(ApiError::Offline(_))));
        std::fs::write(dir.join(DISCOVERY_FILE), r#"{"port": 70000, "token": "abc"}"#).unwrap();
        assert!(Api::discover(&dir).is_err());
        std::fs::write(dir.join(DISCOVERY_FILE), r#"{"port": 8796, "token": "ab\r\nX: y"}"#).unwrap();
        assert!(Api::discover(&dir).is_err(), "a token that would inject a header is refused");
        std::fs::write(dir.join(DISCOVERY_FILE), r#"{"port": 8796, "token": "abc123"}"#).unwrap();
        assert_eq!(Api::discover(&dir).unwrap().port, 8796);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
