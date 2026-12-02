//! LC-GALLERIES: publishing client galleries to the NAS (LOT48) and pulling client picks back,
//! straight from LightCraft, the way Second Brain's `src/client.js` does it.
//!
//! The NAS runs a gallery container that serves whatever is in `<share>/BRAIN/Galleries`
//! (`/galleries` inside the container; the whole share is also mounted read-only as `/lot48`).
//! It reads one state file, `<galleries>/_state/galleries.json`, holding a record per published
//! gallery: the gallery's settings, the folder as the *container* sees it, and what the client has
//! done on the link (`selected`, `arrange`, `arrangeAt`, `proofMotion`). This module is the same
//! writer Second Brain is, so the existing public links keep working:
//!
//! - [`publish`]: copy the photos over (`rsync -a --delete-excluded --exclude '.*'`, a Rust copy
//!   when `rsync` is missing; skipped when the folder already lives on the share, which the
//!   container serves in place as `/lot48/...`), then merge-write the record into `_state`
//!   keeping the client-owned fields of the NAS copy.
//! - [`unpublish`]: the record leaves `_state`; the photos are never touched.
//! - [`pull_picks`]: what the client hearted / dragged into order.
//! - [`public_link`] / [`ensure_album_host`]: the `https://<name>.<zone>?k=<token>` link and the
//!   one-off DNS record (`cloudflared tunnel route dns`) that makes the name answer.
//!
//! **Never hangs the caller on a dead share.** An offline SMB share blocks any file call for
//! minutes. [`mounted`] / [`NasConfig::live`] probe on a helper thread and give up after a timeout;
//! every other function here starts with that probe and returns an error instead of touching a
//! share that did not answer. They still do blocking file I/O (a publish copies gigabytes), so
//! call them from a worker thread, never the UI thread.
//!
//! **Never loses the state file.** It holds every published gallery, so an unreadable copy is
//! never read as "empty and written back": the `.bak` is tried, and if neither parses the write is
//! refused. Writes are temp file → fsync → rename, then the `.bak`; a broken file that is replaced
//! is kept as `galleries.json.corrupt-<hash>` (the same recovery Second Brain's `jsonstore` does).
//!
//! **Config** ([`NasConfig::discover`]) comes from, in order: the environment (`SB_NAS_GALLERIES`,
//! `SB_NAS_VOLUME`, `SB_NAS_VOLUME_MOUNT`, `SB_NO_DNS`), then
//! `~/Library/Application Support/LightCraft/gallery-nas.json` (`storageVolume`, `brainFolder`,
//! `albumZone`, `tunnelId`, `publicBase`), then Second Brain's own
//! `~/second-brain/src/local-defaults.js` (`storage_volume`, `brain_folder`, `album_zone`,
//! `tunnel_id`, `public_base`; override the path with `SB_LOCAL_DEFAULTS`), read at runtime. The
//! values are his machine's settings and are never logged or committed.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

/// How long [`mounted`] / the probe at the start of every call waits for the share to answer.
pub const MOUNT_PROBE: Duration = Duration::from_secs(4);
/// The share as the gallery container sees it (read-only), for folders served in place.
pub const DEFAULT_VOLUME_MOUNT: &str = "/lot48";
/// The galleries folder as the container sees it.
pub const CONTAINER_GALLERIES: &str = "/galleries";
/// How long `cloudflared tunnel route dns` may take.
const DNS_TIMEOUT: Duration = Duration::from_secs(20);
/// Recursion bound for the Rust fallback copy (nested folders in a gallery are shallow).
const MAX_COPY_DEPTH: usize = 40;

const MEDIA_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "heic", "heif", "avif", "tif", "tiff", "mp4", "mov", "m4v", "webm"];

/// Where and how to reach the gallery server's storage. Plain data: build one with
/// [`NasConfig::discover`] (his machine) or [`NasConfig::at`] (tests).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NasConfig {
    /// The share's mount point (`/Volumes/LOT48`). May be empty when only a galleries folder is known.
    pub volume: PathBuf,
    /// The folder the container serves as `/galleries` (`<volume>/BRAIN/Galleries`).
    pub galleries: PathBuf,
    /// The share as the container sees it (`/lot48`).
    pub volume_mount: String,
    /// The DNS zone album hosts live in (`bryanhempsteadmedia.com`); empty = no album hosts.
    pub zone: String,
    /// The named Cloudflare tunnel the album hosts route to; empty = no album hosts.
    pub tunnel_id: String,
    /// The shared host links fall back to (`https://brain.…`), used as `<base>/<name>?k=…`.
    pub public_base: String,
    /// False in tests and when `SB_NO_DNS` is set: [`ensure_album_host`] refuses to make records.
    pub dns_enabled: bool,
}

impl NasConfig {
    /// A share rooted at `root` (the volume): galleries in `<root>/BRAIN/Galleries`, a fake zone,
    /// DNS off. For tests.
    pub fn at(root: impl AsRef<Path>) -> NasConfig {
        let volume = root.as_ref().to_path_buf();
        NasConfig {
            galleries: volume.join("BRAIN").join("Galleries"),
            volume,
            volume_mount: DEFAULT_VOLUME_MOUNT.to_string(),
            zone: "example.test".to_string(),
            tunnel_id: "test-tunnel".to_string(),
            public_base: String::new(),
            dns_enabled: false,
        }
    }

    /// Read the config from this machine (see the module docs). `None` when no galleries folder is
    /// configured (not his machine, or Second Brain's defaults are absent).
    pub fn discover() -> Option<NasConfig> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        NasConfig::discover_with(home.as_deref(), &|k| std::env::var(k).ok())
    }

    /// [`discover`](Self::discover) with the home folder and environment given (for tests).
    pub fn discover_with(home: Option<&Path>, env: &dyn Fn(&str) -> Option<String>) -> Option<NasConfig> {
        let get = |k: &str| env(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        // Second Brain's machine defaults (a JS module), read as text.
        let defaults_path =
            get("SB_LOCAL_DEFAULTS").map(PathBuf::from).or_else(|| home.map(|h| h.join("second-brain").join("src").join("local-defaults.js")));
        let js = defaults_path.and_then(|p| fs::read_to_string(p).ok()).unwrap_or_default();
        let js_value = |k: &str| js_string_value(&js, k);
        // LightCraft's own override file.
        let own: Value = home
            .map(|h| h.join("Library/Application Support/LightCraft/gallery-nas.json"))
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let own_value = |k: &str| own.get(k).and_then(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());

        let volume = get("SB_NAS_VOLUME").or_else(|| own_value("storageVolume")).or_else(|| js_value("storage_volume")).unwrap_or_default();
        let brain = own_value("brainFolder").or_else(|| js_value("brain_folder")).unwrap_or_else(|| "BRAIN".to_string());
        let galleries = match get("SB_NAS_GALLERIES") {
            Some(g) => PathBuf::from(g),
            None if volume.is_empty() => return None,
            None => Path::new(&volume).join(&brain).join("Galleries"),
        };
        Some(NasConfig {
            volume: PathBuf::from(&volume),
            galleries,
            volume_mount: get("SB_NAS_VOLUME_MOUNT").unwrap_or_else(|| DEFAULT_VOLUME_MOUNT.to_string()),
            zone: own_value("albumZone").or_else(|| js_value("album_zone")).unwrap_or_default(),
            tunnel_id: own_value("tunnelId").or_else(|| js_value("tunnel_id")).unwrap_or_default(),
            public_base: own_value("publicBase").or_else(|| js_value("public_base")).unwrap_or_default().trim_end_matches('/').to_string(),
            dns_enabled: get("SB_NO_DNS").is_none(),
        })
    }

    /// The config with the share's *current* mount path, or `None` when it did not answer within
    /// `timeout` (offline, hung, not mounted). The share mounts as `/Volumes/LOT48` or
    /// `/Volumes/LOT48-1` depending on which connection lands first, so a missing path is retried
    /// under a sibling mount name before giving up. Never blocks longer than `timeout`.
    pub fn live(&self, timeout: Duration) -> Option<NasConfig> {
        let me = self.clone();
        with_timeout(timeout, move || {
            let volumes = Path::new("/Volumes");
            let galleries = live_folder_in(volumes, &me.galleries);
            if !galleries.is_dir() {
                return None;
            }
            let volume = if me.volume.as_os_str().is_empty() { me.volume.clone() } else { live_folder_in(volumes, &me.volume) };
            Some(NasConfig { galleries, volume, ..me })
        })
        .flatten()
    }

    fn state_dir(&self) -> PathBuf {
        self.galleries.join("_state")
    }

    fn state_path(&self) -> PathBuf {
        self.state_dir().join("galleries.json")
    }
}

/// Is the share mounted and answering? Returns false (never hangs) within about `timeout`.
pub fn mounted(cfg: &NasConfig, timeout: Duration) -> bool {
    cfg.live(timeout).is_some()
}

/// Run `f` on a helper thread and wait at most `timeout` for it. A call stuck on a hung share
/// leaves its thread behind (it ends when the share answers or the process does) but never the
/// caller.
fn with_timeout<T: Send + 'static>(timeout: Duration, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("gallery-nas-probe".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.recv_timeout(timeout).ok()
}

/// `p`, or, when it does not exist and sits under `<volumes>/<name>[-N]`, the same path under a
/// sibling mount of the same share (`LOT48` <-> `LOT48-1`).
fn live_folder_in(volumes: &Path, p: &Path) -> PathBuf {
    if p.exists() {
        return p.to_path_buf();
    }
    let Ok(rel) = p.strip_prefix(volumes) else { return p.to_path_buf() };
    let mut comps = rel.components();
    let Some(Component::Normal(name)) = comps.next() else { return p.to_path_buf() };
    let rest = comps.as_path();
    let name = name.to_string_lossy().to_string();
    let stem = mount_stem(&name);
    let Ok(entries) = fs::read_dir(volumes) else { return p.to_path_buf() };
    for entry in entries.flatten() {
        let other = entry.file_name().to_string_lossy().to_string();
        if other == name || mount_stem(&other) != stem {
            continue;
        }
        let alt = volumes.join(&other).join(rest);
        if alt.exists() {
            return alt;
        }
    }
    p.to_path_buf()
}

/// `LOT48-1` -> `LOT48` (a trailing `-<digits>` is macOS's "second mount of the same name").
fn mount_stem(name: &str) -> &str {
    match name.rsplit_once('-') {
        Some((stem, digits)) if !stem.is_empty() && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => stem,
        _ => name,
    }
}

/// The value of `key: '...'` (a quoted string) in a JS object-literal module such as Second
/// Brain's `local-defaults.js`. Comment lines are skipped; nothing is evaluated.
fn js_string_value(src: &str, key: &str) -> Option<String> {
    for line in src.lines() {
        let t = line.trim();
        if t.starts_with("//") {
            continue;
        }
        let Some(rest) = t.strip_prefix(key) else { continue };
        let Some(rest) = rest.trim_start().strip_prefix(':') else { continue };
        let mut chars = rest.trim_start().chars();
        let quote = chars.next()?;
        if quote != '\'' && quote != '"' {
            continue;
        }
        let mut out = String::new();
        let mut escaped = false;
        for c in chars {
            if escaped {
                out.push(c);
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == quote {
                return Some(out.trim().to_string()).filter(|s| !s.is_empty());
            } else {
                out.push(c);
            }
        }
    }
    None
}

// ── names and links ──────────────────────────────────────────────────────

/// Letters with a plain-ASCII base, so "Café" -> "cafe" the way Unicode NFKD plus dropping the
/// accent does in Second Brain's `slugify` (Latin-1 and Latin Extended-A).
fn ascii_base(c: char) -> Option<char> {
    let table: &[(&str, char)] = &[
        ("ÀÁÂÃÄÅĀĂĄ", 'A'),
        ("àáâãäåāăą", 'a'),
        ("ÇĆĈĊČ", 'C'),
        ("çćĉċč", 'c'),
        ("ĎĐ", 'D'),
        ("ďđ", 'd'),
        ("ÈÉÊËĒĔĖĘĚ", 'E'),
        ("èéêëēĕėęě", 'e'),
        ("ĜĞĠĢ", 'G'),
        ("ĝğġģ", 'g'),
        ("ĤĦ", 'H'),
        ("ĥħ", 'h'),
        ("ÌÍÎÏĨĪĬĮİ", 'I'),
        ("ìíîïĩīĭįı", 'i'),
        ("Ĵ", 'J'),
        ("ĵ", 'j'),
        ("Ķ", 'K'),
        ("ķ", 'k'),
        ("ĹĻĽĿŁ", 'L'),
        ("ĺļľŀł", 'l'),
        ("ÑŃŅŇ", 'N'),
        ("ñńņň", 'n'),
        ("ÒÓÔÕÖØŌŎŐ", 'O'),
        ("òóôõöøōŏő", 'o'),
        ("ŔŖŘ", 'R'),
        ("ŕŗř", 'r'),
        ("ŚŜŞŠ", 'S'),
        ("śŝşš", 's'),
        ("ŢŤŦ", 'T'),
        ("ţťŧ", 't'),
        ("ÙÚÛÜŨŪŬŮŰŲ", 'U'),
        ("ùúûüũūŭůűų", 'u'),
        ("Ŵ", 'W'),
        ("ŵ", 'w'),
        ("ÝŶŸ", 'Y'),
        ("ýÿŷ", 'y'),
        ("ŹŻŽ", 'Z'),
        ("źżž", 'z'),
    ];
    table.iter().find(|(set, _)| set.contains(c)).map(|(_, base)| *base)
}

/// Second Brain's `slugify`: lowercase ASCII words joined by `-`, at most 48 characters.
pub fn slugify(name: &str) -> String {
    // 1. fold accents; every other character outside [A-Za-z0-9_ whitespace -] becomes a space
    //    (an accent leaves a space behind in the original, which only matters mid-word).
    let mut spaced = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            spaced.push(c);
        } else if c.is_whitespace() {
            spaced.push(' ');
        } else if let Some(base) = ascii_base(c) {
            spaced.push(base);
            spaced.push(' ');
        } else {
            spaced.push(' ');
        }
    }
    // 2. whitespace runs -> '-', '-' runs -> '-', lowercase.
    let mut out = String::new();
    for word in spaced.split_whitespace() {
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(&word.to_ascii_lowercase());
    }
    let mut collapsed = String::new();
    for c in out.chars() {
        if c == '-' && collapsed.ends_with('-') {
            continue;
        }
        collapsed.push(c);
    }
    let cut: String = collapsed.chars().take(48).collect();
    cut.trim_matches('-').to_string()
}

fn str_field<'a>(rec: &'a Value, key: &str) -> &'a str {
    rec.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The gallery's subdomain / path name: its `host` if set, else the slug of its name, else its id.
pub fn host_for(rec: &Value) -> String {
    let host = str_field(rec, "host").trim();
    if !host.is_empty() {
        return host.to_string();
    }
    let slug = slugify(str_field(rec, "name"));
    if slug.is_empty() { str_field(rec, "id").to_string() } else { slug }
}

/// `encodeURIComponent`.
fn uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The album host for a gallery (`<name>.<zone>`), or `None` when no zone / tunnel is configured.
pub fn album_host(cfg: &NasConfig, rec: &Value) -> Option<String> {
    if cfg.zone.is_empty() || cfg.tunnel_id.is_empty() {
        return None;
    }
    let host = host_for(rec);
    if host.is_empty() { None } else { Some(format!("{host}.{}", cfg.zone)) }
}

/// The link a client opens: `https://<name>.<zone>?k=<token>` (plus `&c=<recipient>`), the album
/// host form of Second Brain's `shareLink`. Without a zone and tunnel it falls back to the shared
/// host's path form `<public_base>/<name>?k=<token>`, and to an empty string with neither.
pub fn public_link(cfg: &NasConfig, rec: &Value) -> String {
    public_link_for(cfg, rec, None)
}

/// [`public_link`] for one recipient (`&c=<recipient>`).
pub fn public_link_for(cfg: &NasConfig, rec: &Value, recipient: Option<&str>) -> String {
    let token = str_field(rec, "token");
    let mut url = if let Some(host) = album_host(cfg, rec) {
        format!("https://{host}?k={token}")
    } else if !cfg.public_base.is_empty() {
        format!("{}/{}?k={token}", cfg.public_base, host_for(rec))
    } else {
        return String::new();
    };
    if let Some(r) = recipient.filter(|r| !r.is_empty()) {
        url.push_str("&c=");
        url.push_str(&uri_component(r));
    }
    url
}

/// Make the gallery's album host answer: `cloudflared tunnel route dns <tunnel> <host>.<zone>`.
/// Only runs when the command layer asks (it adds a real DNS record on his zone); "already exists"
/// counts as success. Returns the full host name. Errors say what is missing (no zone / tunnel,
/// DNS switched off, `cloudflared` not installed, or what cloudflared said).
pub fn ensure_album_host(cfg: &NasConfig, host: &str) -> Result<String, String> {
    if cfg.zone.is_empty() || cfg.tunnel_id.is_empty() {
        return Err("no album zone / tunnel configured, so there is no album link to make".to_string());
    }
    if !cfg.dns_enabled {
        return Err("DNS records are switched off here (SB_NO_DNS or a test config)".to_string());
    }
    let host = host.trim().trim_matches('.').to_ascii_lowercase();
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') {
        return Err(format!("`{host}` is not a usable host name"));
    }
    let full = if host.ends_with(&format!(".{}", cfg.zone)) { host } else { format!("{host}.{}", cfg.zone) };
    let bin = cloudflared_bin();
    run_route_dns(&bin, &cfg.tunnel_id, &full, DNS_TIMEOUT)?;
    Ok(full)
}

fn cloudflared_bin() -> PathBuf {
    ["/opt/homebrew/bin/cloudflared", "/usr/local/bin/cloudflared"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("cloudflared"))
}

fn run_route_dns(bin: &Path, tunnel: &str, full_host: &str, timeout: Duration) -> Result<(), String> {
    let mut child = Command::new(bin)
        .args(["tunnel", "route", "dns", tunnel, full_host])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "cloudflared is not installed (brew install cloudflared), so the album link can't be made".to_string()
            } else {
                format!("cloudflared could not start: {e}")
            }
        })?;
    // Drain both pipes on threads so a chatty child can't block on a full pipe while we wait.
    let out = child.stdout.take().map(|mut s| std::thread::spawn(move || read_all(&mut s)));
    let err = child.stderr.take().map(|mut s| std::thread::spawn(move || read_all(&mut s)));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("cloudflared did not answer in time".to_string());
            }
            Err(e) => return Err(format!("cloudflared failed: {e}")),
        }
    };
    let text = [out, err].into_iter().flatten().filter_map(|h| h.join().ok()).collect::<Vec<_>>().join("\n");
    if status.success() {
        return Ok(());
    }
    // cloudflared exits non-zero when the record is already ours: that is success.
    let lower = text.to_ascii_lowercase();
    if ["already exists", "already configured", "already points"].iter().any(|p| lower.contains(p)) {
        return Ok(());
    }
    let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no message");
    Err(format!("album host not created: {first}"))
}

fn read_all(r: &mut impl std::io::Read) -> String {
    let mut buf = Vec::new();
    let _ = r.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).to_string()
}

// ── the state file ───────────────────────────────────────────────────────

/// One writer at a time within this process (Second Brain's `updateAsync` lane).
static STATE_LOCK: Mutex<()> = Mutex::new(());
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct StateRead {
    /// The whole state object, `galleries` guaranteed to be an array.
    state: Map<String, Value>,
    /// The main file's bytes as read (to skip a no-op write); `None` when it did not exist / was unusable.
    current: Option<Vec<u8>>,
    /// The main file existed but could not be used: kept as `.corrupt-<hash>` before it is replaced.
    corrupt: Option<Vec<u8>>,
}

fn parse_state(bytes: &[u8]) -> Option<Map<String, Value>> {
    let Value::Object(mut map) = serde_json::from_slice::<Value>(bytes).ok()? else { return None };
    match map.get("galleries") {
        None | Some(Value::Null) => {
            map.insert("galleries".to_string(), Value::Array(Vec::new()));
        }
        Some(Value::Array(_)) => {}
        Some(_) => return None,
    }
    Some(map)
}

fn bak_path(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_os_string();
    s.push(".bak");
    PathBuf::from(s)
}

fn read_state(path: &Path) -> Result<StateRead, String> {
    let bak = || fs::read(bak_path(path)).ok().and_then(|b| parse_state(&b));
    match fs::read(path) {
        Ok(bytes) => match parse_state(&bytes) {
            Some(state) => Ok(StateRead { state, current: Some(bytes), corrupt: None }),
            None => match bak() {
                Some(state) => Ok(StateRead { state, current: None, corrupt: Some(bytes) }),
                None => Err("the published gallery state on the NAS is unreadable (and so is its backup); not touching it".to_string()),
            },
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let state = bak().unwrap_or_else(|| {
                let mut m = Map::new();
                m.insert("galleries".to_string(), Value::Array(Vec::new()));
                m
            });
            Ok(StateRead { state, current: None, corrupt: None })
        }
        Err(e) => Err(format!("cannot read the published gallery state: {e}")),
    }
}

fn galleries_of(state: &Map<String, Value>) -> &[Value] {
    state.get("galleries").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// temp file in the same folder -> fsync -> rename.
fn atomic_write(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = dest.parent().ok_or_else(|| "no folder to write into".to_string())?;
    let name = dest.file_name().and_then(OsStr::to_str).unwrap_or("state");
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{name}.{}.{n}.tmp", std::process::id()));
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, dest)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {e}", dest.display()));
    }
    Ok(())
}

/// Read -> change -> write the state file under the process lock. `change` gets the `galleries`
/// array; an `Err` from it writes nothing.
fn update_state(cfg: &NasConfig, change: impl FnOnce(&mut Vec<Value>) -> Result<(), String>) -> Result<(), String> {
    let _guard = STATE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = cfg.state_path();
    fs::create_dir_all(cfg.state_dir()).map_err(|e| format!("cannot make the state folder: {e}"))?;
    let StateRead { mut state, current, corrupt } = read_state(&path)?;
    let mut list = match state.remove("galleries") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    change(&mut list)?;
    state.insert("galleries".to_string(), Value::Array(list));
    let json = serde_json::to_vec(&Value::Object(state)).map_err(|e| format!("cannot encode the state: {e}"))?;
    if current.as_deref() == Some(json.as_slice()) {
        return Ok(());
    }
    if let Some(bytes) = corrupt {
        // keep what we are about to replace: it is the only copy of whatever was in it
        let keep = path.with_file_name(format!("galleries.json.corrupt-{:08x}{:x}", crc32fast::hash(&bytes), bytes.len()));
        if !keep.exists() {
            let _ = fs::write(keep, &bytes);
        }
    }
    atomic_write(&path, &json)?;
    // the backup holds the same value as the main file (written after it lands)
    let _ = atomic_write(&bak_path(&path), &json);
    Ok(())
}

// ── picks ────────────────────────────────────────────────────────────────

/// What the client did on the link, as the NAS copy of the record holds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picks {
    /// File names the client hearted.
    pub selected: Vec<String>,
    /// The tile order the client dragged into (file names); empty when they never did.
    pub arrange: Vec<String>,
    /// When that order was set (ms since the epoch); 0 when unknown.
    pub arrange_at: u64,
}

impl Picks {
    /// Merge into the app's record the way `pullClientPicks` does: the hearts always come home;
    /// the tile order only when there is one and the client's is not older than the app's.
    pub fn apply_to(&self, record: &mut Value) {
        let Some(obj) = record.as_object_mut() else { return };
        obj.insert("selected".to_string(), strings_value(&self.selected));
        let mine = obj.get("arrangeAt").and_then(Value::as_f64).unwrap_or(0.0);
        if !self.arrange.is_empty() && self.arrange_at as f64 >= mine {
            obj.insert("arrange".to_string(), strings_value(&self.arrange));
            if self.arrange_at > 0 {
                obj.insert("arrangeAt".to_string(), Value::from(self.arrange_at));
            }
        }
    }
}

fn strings_value(v: &[String]) -> Value {
    Value::Array(v.iter().cloned().map(Value::String).collect())
}

fn string_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// What the client has hearted / ordered on the link for gallery `id`.
pub fn pull_picks(cfg: &NasConfig, id: &str) -> Result<Picks, String> {
    let live = require_live(cfg)?;
    let read = read_state(&live.state_path())?;
    let rec =
        galleries_of(&read.state).iter().find(|g| g.get("id").and_then(Value::as_str) == Some(id)).ok_or_else(|| "not published yet".to_string())?;
    Ok(Picks {
        selected: string_list(rec.get("selected")),
        arrange: string_list(rec.get("arrange")),
        arrange_at: rec.get("arrangeAt").and_then(Value::as_f64).map(|f| f.max(0.0) as u64).unwrap_or(0),
    })
}

/// The ids of the galleries the server is serving (from its state file).
pub fn published_ids(cfg: &NasConfig) -> Result<Vec<String>, String> {
    let live = require_live(cfg)?;
    let read = read_state(&live.state_path())?;
    Ok(galleries_of(&read.state).iter().filter_map(|g| g.get("id").and_then(Value::as_str).map(str::to_string)).collect())
}

fn require_live(cfg: &NasConfig) -> Result<NasConfig, String> {
    cfg.live(MOUNT_PROBE).ok_or_else(|| "LOT48 is not mounted, open it in Finder first".to_string())
}

// ── unpublish ────────────────────────────────────────────────────────────

/// Take a gallery off the server: only its record leaves `_state`; the photos, wherever they live,
/// are never touched. The link stops resolving; publishing again puts it straight back.
/// `Ok(true)` when a record was removed, `Ok(false)` when there was none.
pub fn unpublish(cfg: &NasConfig, id: &str) -> Result<bool, String> {
    let live = require_live(cfg)?;
    let mut removed = false;
    update_state(&live, |list| {
        let before = list.len();
        list.retain(|g| g.get("id").and_then(Value::as_str) != Some(id));
        removed = list.len() != before;
        Ok(())
    })?;
    Ok(removed)
}

// ── publish ──────────────────────────────────────────────────────────────

/// How the photos got onto the share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyMethod {
    Rsync,
    /// `rsync` was not available: the built-in mirror copy.
    Builtin,
}

/// Progress of a publish, for a UI that wants to say what it is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Photos,
    Record,
}

/// What a publish did.
#[derive(Clone, Debug, PartialEq)]
pub struct PublishOutcome {
    /// The public link (album-host form).
    pub link: String,
    /// Where the photos are on the share.
    pub dest: PathBuf,
    /// The folder as the container sees it (`/galleries/<name>` or `/lot48/...`), as written to the record.
    pub served: String,
    /// Media files in `dest`.
    pub photos: usize,
    /// True when the folder already lives on the share and was served in place (nothing copied).
    pub linked: bool,
    /// How the photos were copied; `None` when nothing was.
    pub copied: Option<CopyMethod>,
}

/// Publish a gallery record (Second Brain's `galleries.json` shape: `id`, `folder`, `token`,
/// `name`, ...). See the module docs.
pub fn publish(cfg: &NasConfig, record: &Value) -> Result<PublishOutcome, String> {
    publish_with(cfg, record, &mut |_| {})
}

/// [`publish`] reporting [`Stage`]s.
pub fn publish_with(cfg: &NasConfig, record: &Value, on_stage: &mut dyn FnMut(Stage)) -> Result<PublishOutcome, String> {
    let id = str_field(record, "id").to_string();
    if id.is_empty() {
        return Err("the gallery has no id".to_string());
    }
    if str_field(record, "token").is_empty() {
        return Err("the gallery has no link key (token) yet".to_string());
    }
    let folder_text = str_field(record, "folder").trim();
    if folder_text.is_empty() {
        return Err("the gallery has no folder".to_string());
    }
    let live = require_live(cfg)?;
    // a folder on a drive that remounted under another name is still the same folder
    let folder = live_folder_in(Path::new("/Volumes"), Path::new(folder_text));
    if folder.components().any(|c| c == Component::ParentDir) {
        return Err("the gallery folder has a `..` in it".to_string());
    }
    if !folder.is_dir() {
        return Err(format!("the gallery folder is not there: {}", folder.display()));
    }
    fs::create_dir_all(live.state_dir()).map_err(|e| format!("cannot make the state folder: {e}"))?;

    let published = read_state(&live.state_path())?;
    let served = served_paths(&live, &id, &folder, galleries_of(&published.state))?;
    let mut copied = None;
    if served.here.is_none() {
        on_stage(Stage::Photos);
        copied = Some(copy_photos(&folder, &served.dest)?);
    }
    on_stage(Stage::Record);
    // the copy above may have run for a long time: the record is merged into the state read NOW
    write_record(&live, record, &served.served)?;
    let link = public_link(&live, record);
    Ok(PublishOutcome { link, photos: count_media(&served.dest), dest: served.dest, served: served.served, linked: served.here.is_some(), copied })
}

/// Merge the app's record into the NAS copy, keeping what the client owns there.
fn write_record(cfg: &NasConfig, g: &Value, served: &str) -> Result<(), String> {
    let id = str_field(g, "id").to_string();
    update_state(cfg, |list| {
        let theirs = list.iter().find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str())).cloned();
        let record = merged_record(g, theirs.as_ref(), served);
        list.retain(|x| x.get("id").and_then(Value::as_str) != Some(id.as_str()));
        list.push(record);
        Ok(())
    })
}

/// JS truthiness for the "keep the NAS copy's field if it has one" rules (`[]` is truthy).
fn truthy(v: Option<&Value>) -> Option<&Value> {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => None,
        Some(other) => Some(other),
    }
}

fn number(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(0.0)
}

/// `writeNasRecord`'s merge: the app's record with `folder` rewritten, and the client-owned fields
/// (`selected`, `arrange`, `arrangeAt`, `proofMotion`) kept from the NAS copy.
fn merged_record(g: &Value, theirs: Option<&Value>, served: &str) -> Value {
    let mut rec = g.as_object().cloned().unwrap_or_default();
    rec.insert("folder".to_string(), Value::String(served.to_string()));
    let their = |k: &str| theirs.and_then(|t| truthy(t.get(k)));
    let mine = |k: &str| truthy(g.get(k));
    let empty_list = || Value::Array(Vec::new());

    // never trample client favourites
    rec.insert("selected".to_string(), their("selected").or_else(|| mine("selected")).cloned().unwrap_or_else(empty_list));
    // ...or the order they dragged the tiles into, unless he set the order in the app AFTER them
    let app_newer = number(g.get("arrangeAt")) > number(theirs.and_then(|t| t.get("arrangeAt")));
    let arrange = match their("arrange") {
        Some(a) if !app_newer => a.clone(),
        _ => mine("arrange").cloned().unwrap_or_else(empty_list),
    };
    rec.insert("arrange".to_string(), arrange);
    let at = number(g.get("arrangeAt")).max(number(theirs.and_then(|t| t.get("arrangeAt"))));
    if at > 0.0 {
        rec.insert("arrangeAt".to_string(), if at.fract() == 0.0 && at < 9.0e15 { Value::from(at as u64) } else { Value::from(at) });
    } else {
        rec.remove("arrangeAt");
    }
    // ...or how they set the boards moving
    rec.insert(
        "proofMotion".to_string(),
        their("proofMotion").or_else(|| mine("proofMotion")).cloned().unwrap_or_else(|| Value::String("turn".to_string())),
    );
    Value::Object(rec)
}

struct Served {
    /// Where the folder sits under the share when it is already on it (`MY MEDIA/shoot`).
    here: Option<String>,
    /// Where the photos are / go.
    dest: PathBuf,
    /// The folder as the container sees it.
    served: String,
}

/// `Some(rel)` when `p` is inside `volume` (and not the volume itself).
fn on_volume(volume: &Path, p: &Path) -> Option<PathBuf> {
    if volume.as_os_str().is_empty() {
        return None;
    }
    let rel = p.strip_prefix(volume).ok()?;
    if rel.as_os_str().is_empty() { None } else { Some(rel.to_path_buf()) }
}

fn served_paths(cfg: &NasConfig, id: &str, folder: &Path, published: &[Value]) -> Result<Served, String> {
    let mut base = folder.file_name().and_then(OsStr::to_str).unwrap_or("").to_string();
    let here = on_volume(&cfg.volume, folder);
    // directly inside BRAIN/Galleries = its own folder, served as /galleries/<name>
    let owns = folder
        .strip_prefix(&cfg.galleries)
        .ok()
        .map(|rel| rel.components().count() == 1 && rel != Path::new("_state") && rel != Path::new("_INBOX"))
        .unwrap_or(false);
    if here.is_none() {
        // Two shoots on different drives can share a folder name, and the copy deletes what the
        // source lacks, so a second one would empty the first. Take another name if it is held.
        let claim = format!("{CONTAINER_GALLERIES}/{base}");
        let held = published
            .iter()
            .any(|x| x.get("id").and_then(Value::as_str) != Some(id) && x.get("folder").and_then(Value::as_str) == Some(claim.as_str()));
        if held {
            base = format!("{base}-{id}");
        }
    }
    if base.is_empty() || base == "." || base == ".." || base == "_state" || base == "_INBOX" || base.contains('/') {
        return Err(format!("`{base}` can't be used as a gallery folder name on the server"));
    }
    match here {
        Some(rel) if !owns => {
            let rel_text = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/");
            Ok(Served { served: format!("{}/{rel_text}", cfg.volume_mount.trim_end_matches('/')), dest: folder.to_path_buf(), here: Some(rel_text) })
        }
        Some(rel) => {
            Ok(Served { served: format!("{CONTAINER_GALLERIES}/{base}"), dest: folder.to_path_buf(), here: Some(rel.to_string_lossy().to_string()) })
        }
        None => Ok(Served { served: format!("{CONTAINER_GALLERIES}/{base}"), dest: cfg.galleries.join(&base), here: None }),
    }
}

fn count_media(dir: &Path) -> usize {
    fn walk(dir: &Path, depth: usize, n: &mut usize) {
        if depth > MAX_COPY_DEPTH {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                walk(&e.path(), depth + 1, n);
            } else if t.is_file() {
                let ext = Path::new(&name).extension().and_then(OsStr::to_str).unwrap_or("").to_ascii_lowercase();
                if MEDIA_EXTENSIONS.contains(&ext.as_str()) {
                    *n += 1;
                }
            }
        }
    }
    let mut n = 0;
    walk(dir, 0, &mut n);
    n
}

// ── copying the photos ───────────────────────────────────────────────────

/// `rsync -a --delete --delete-excluded --exclude '.*' <folder>/ <dest>/`, or the built-in mirror when
/// `rsync` is not installed. A failing rsync is an error (not retried by the fallback: it ran).
fn copy_photos(folder: &Path, dest: &Path) -> Result<CopyMethod, String> {
    fs::create_dir_all(dest).map_err(|e| format!("cannot make {}: {e}", dest.display()))?;
    let mut src = folder.as_os_str().to_os_string();
    src.push("/");
    let mut dst = dest.as_os_str().to_os_string();
    dst.push("/");
    let run = Command::new("rsync")
        // `--delete` too: macOS's openrsync (2.6.9-compatible) does NOT delete vanished files with
        // `--delete-excluded` alone, so a photo taken out of the gallery would stay on the link.
        .args(["-a", "--delete", "--delete-excluded", "--exclude", ".*"])
        .arg(&src)
        .arg(&dst)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    match run {
        Ok(out) if out.status.success() => Ok(CopyMethod::Rsync),
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: String = err.chars().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect();
            Err(if tail.trim().is_empty() { format!("rsync failed ({})", out.status) } else { tail.trim().to_string() })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            mirror_tree(folder, dest, 0)?;
            Ok(CopyMethod::Builtin)
        }
        Err(e) => Err(format!("rsync could not start: {e}")),
    }
}

/// The built-in `rsync -a --delete-excluded --exclude '.*'`: copy what is new or changed, skip
/// dot files, delete from `dst` whatever `src` lacks (dot files included).
fn mirror_tree(src: &Path, dst: &Path, depth: usize) -> Result<(), String> {
    if depth > MAX_COPY_DEPTH {
        return Err(format!("{} is nested too deep to copy", src.display()));
    }
    fs::create_dir_all(dst).map_err(|e| format!("cannot make {}: {e}", dst.display()))?;
    let mut wanted: HashSet<std::ffi::OsString> = HashSet::new();
    let entries = fs::read_dir(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        let (from, to) = (entry.path(), dst.join(&name));
        if kind.is_dir() {
            if to.exists() && !to.is_dir() {
                fs::remove_file(&to).map_err(|e| format!("cannot replace {}: {e}", to.display()))?;
            }
            mirror_tree(&from, &to, depth + 1)?;
        } else if kind.is_file() {
            let from_meta = fs::metadata(&from).map_err(|e| format!("cannot read {}: {e}", from.display()))?;
            let same = fs::metadata(&to)
                .map(|m| m.is_file() && m.len() == from_meta.len() && m.modified().ok() == from_meta.modified().ok())
                .unwrap_or(false);
            if !same {
                if to.is_dir() {
                    fs::remove_dir_all(&to).map_err(|e| format!("cannot replace {}: {e}", to.display()))?;
                }
                fs::copy(&from, &to).map_err(|e| format!("cannot copy {}: {e}", from.display()))?;
                if let (Ok(mtime), Ok(f)) = (from_meta.modified(), fs::OpenOptions::new().write(true).open(&to)) {
                    let _ = f.set_modified(mtime);
                }
            }
        } else {
            continue; // symlinks and specials are not published
        }
        wanted.insert(name);
    }
    if let Ok(existing) = fs::read_dir(dst) {
        for entry in existing.flatten() {
            if wanted.contains(&entry.file_name()) {
                continue;
            }
            let p = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            let gone = if kind.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
            gone.map_err(|e| format!("cannot remove {}: {e}", p.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests_gallery_nas.rs"]
mod tests;
