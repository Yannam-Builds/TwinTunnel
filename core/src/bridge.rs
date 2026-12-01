//! The door the browser extension knocks on: a tiny HTTP server on 127.0.0.1 (nothing to register,
//! no extra libraries). Same shape as Plexo's: /ping, /add, /confirm.
//!
//! Web pages can't use it: Host must be a loopback name (blocks DNS rebinding), a browser's Origin
//! must be an extension's, and POSTs must be JSON (which a page can't send cross-origin without a
//! preflight that only an extension's origin passes). An /add is only an offer: the download starts
//! when the extension confirms that the browser's own copy is gone, so it never ends up in both.

use crate::download::{Downloads, Extra};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Plexo uses 19288-19290, so both can run side by side.
pub const PORTS: [u16; 3] = [19488, 19489, 19490];
pub const API: u32 = 1;
// A .torrent file arrives base64-encoded in the body.
const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_TORRENT: usize = 5 * 1024 * 1024;
const OFFER_LIFE: Duration = Duration::from_secs(15);
const PROBE_DEADLINE: Duration = Duration::from_secs(8);

type OnOpen = Arc<dyn Fn(String) + Send + Sync>;

struct Offer {
    url: String,
    torrent: Option<Vec<u8>>,
    extra: Option<Extra>,
    made: Instant,
}

pub struct Bridge {
    downloads: Arc<Downloads>,
    on_open: OnOpen,
    port: AtomicU16,
    /// Unix seconds of the extension's last request (0 = never this run).
    seen: AtomicI64,
    offers: Mutex<HashMap<String, Offer>>,
}

#[derive(Deserialize)]
struct AddReq {
    url: String,
    browser: Option<Extra>,
    #[serde(rename = "minBytes")]
    min_bytes: Option<u64>,
    /// A .torrent file the extension fetched itself (base64), when `url` points at one.
    torrent: Option<String>,
}

impl Bridge {
    /// Starts listening on the first free port. `on_open` is called with magnet links, which the
    /// app shows in its file picker.
    pub async fn start(downloads: Arc<Downloads>, on_open: OnOpen) -> Arc<Bridge> {
        let b = Arc::new(Bridge { downloads, on_open, port: AtomicU16::new(0), seen: AtomicI64::new(0), offers: Default::default() });
        for p in PORTS {
            if let Ok(l) = TcpListener::bind(("127.0.0.1", p)).await {
                b.port.store(p, Ordering::Relaxed);
                let me = b.clone();
                tokio::spawn(async move {
                    loop {
                        let Ok((s, _)) = l.accept().await else { continue };
                        let me = me.clone();
                        tokio::spawn(async move {
                            let _ = tokio::time::timeout(Duration::from_secs(20), me.serve(s, p)).await;
                        });
                    }
                });
                return b;
            }
        }
        tracing::warn!("browser bridge: ports {PORTS:?} are all taken");
        b
    }

    pub fn status(&self) -> Value {
        let seen = self.seen.load(Ordering::Relaxed);
        let now = chrono::Utc::now().timestamp();
        json!({
            "port": self.port.load(Ordering::Relaxed),
            "connected": seen > 0 && now - seen < 120,
            "lastSeen": seen,
        })
    }

    fn touch(&self) {
        self.seen.store(chrono::Utc::now().timestamp(), Ordering::Relaxed);
    }

    async fn serve(&self, mut s: TcpStream, port: u16) {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let head_end = loop {
            let Ok(n) = s.read(&mut tmp).await else { return };
            if n == 0 {
                return;
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            if buf.len() > 16 * 1024 {
                return;
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let mut lines = head.lines();
        let first = lines.next().unwrap_or("");
        let (method, path) = {
            let mut it = first.split_whitespace();
            (it.next().unwrap_or("").to_string(), it.next().unwrap_or("/").split('?').next().unwrap_or("/").to_string())
        };
        let header = |name: &str| -> Option<String> {
            head.lines().skip(1).find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
            })
        };
        let host_ok = matches!(header("host"), Some(h) if h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"));
        let origin = header("origin");
        let origin_ok = origin.as_deref().map_or(true, is_extension_origin);
        if !host_ok || !origin_ok {
            return reply(&mut s, 403, None, None).await;
        }
        let cors = origin;
        if method == "OPTIONS" {
            return reply(&mut s, 204, cors.as_deref(), None).await;
        }
        let mut body = Vec::new();
        if method == "POST" {
            if !header("content-type").unwrap_or_default().to_lowercase().starts_with("application/json") {
                return reply(&mut s, 415, cors.as_deref(), None).await;
            }
            let len: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
            if len > MAX_BODY {
                return reply(&mut s, 413, cors.as_deref(), None).await;
            }
            body = buf[head_end..].to_vec();
            while body.len() < len {
                let Ok(n) = s.read(&mut tmp).await else { return };
                if n == 0 {
                    return;
                }
                body.extend_from_slice(&tmp[..n]);
            }
            body.truncate(len);
        }
        let (code, out) = self.route(&method, &path, &body).await;
        reply(&mut s, code, cors.as_deref(), out).await
    }

    async fn route(&self, method: &str, path: &str, body: &[u8]) -> (u16, Option<Value>) {
        match (method, path) {
            ("GET", "/ping") => {
                self.touch();
                (200, Some(json!({ "app": "twintunnel", "version": env!("CARGO_PKG_VERSION"), "api": API })))
            }
            ("POST", "/add") => {
                let Ok(req) = serde_json::from_slice::<AddReq>(body) else { return (400, None) };
                self.touch();
                self.add(req).await
            }
            ("POST", "/confirm") => {
                let token = serde_json::from_slice::<Value>(body).ok().and_then(|v| v.get("token")?.as_str().map(String::from));
                let Some(offer) = token.and_then(|t| self.offers.lock().unwrap().remove(&t)) else { return (410, None) };
                if offer.made.elapsed() > OFFER_LIFE {
                    return (410, None);
                }
                if let Some(bytes) = offer.torrent {
                    let path = self.downloads.engine.dir.join("torrents").join(format!("incoming-{}.torrent", uuid::Uuid::new_v4()));
                    if std::fs::create_dir_all(path.parent().unwrap()).and_then(|_| std::fs::write(&path, bytes)).is_err() {
                        return (422, None);
                    }
                    (self.on_open)(path.to_string_lossy().into_owned());
                    return (200, Some(json!({})));
                }
                if offer.url.starts_with("magnet:") {
                    (self.on_open)(offer.url);
                    return (200, Some(json!({})));
                }
                match self.downloads.add_with(&offer.url, vec![], None, false, offer.extra).await {
                    Ok(_) => (200, Some(json!({}))),
                    Err(e) => {
                        tracing::warn!("browser download failed to start: {e:#}");
                        (422, None)
                    }
                }
            }
            _ => (404, None),
        }
    }

    async fn add(&self, req: AddReq) -> (u16, Option<Value>) {
        let url = req.url.trim().to_string();
        if let Some(b64) = req.torrent {
            use base64::Engine as _;
            let bytes = match base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                Ok(b) if b.len() <= MAX_TORRENT && b.first() == Some(&b'd') => b,
                _ => return (400, None),
            };
            return self.offer(Offer { url, torrent: Some(bytes), extra: None, made: Instant::now() });
        }
        let magnet = url.starts_with("magnet:");
        if !magnet && !(url.starts_with("http://") || url.starts_with("https://")) {
            return (400, None);
        }
        let extra = req.browser.and_then(Extra::checked);
        if !magnet {
            // Ask the server (through a network) first: a refusal here leaves the file with the
            // browser, and a small file can be skipped.
            match tokio::time::timeout(PROBE_DEADLINE, self.downloads.probe(&url, extra.as_ref())).await {
                Ok(Ok(total)) => {
                    if let (Some(min), Some(t)) = (req.min_bytes, total) {
                        if t < min {
                            return (422, None);
                        }
                    }
                }
                _ => return (422, None),
            }
        }
        self.offer(Offer { url, torrent: None, extra, made: Instant::now() })
    }

    fn offer(&self, offer: Offer) -> (u16, Option<Value>) {
        let token = uuid::Uuid::new_v4().simple().to_string();
        let mut offers = self.offers.lock().unwrap();
        offers.retain(|_, o| o.made.elapsed() < OFFER_LIFE);
        offers.insert(token.clone(), offer);
        (200, Some(json!({ "token": token })))
    }
}

fn is_extension_origin(o: &str) -> bool {
    let rest = o.strip_prefix("chrome-extension://").or_else(|| o.strip_prefix("moz-extension://"));
    matches!(rest, Some(id) if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

async fn reply(s: &mut TcpStream, code: u16, origin: Option<&str>, body: Option<Value>) {
    let reason = match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        410 => "Gone",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        _ => "Unprocessable Entity",
    };
    let mut head = format!("HTTP/1.1 {code} {reason}\r\nConnection: close\r\n");
    if let Some(o) = origin {
        head += &format!("Access-Control-Allow-Origin: {o}\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Allow-Methods: GET, POST\r\nVary: Origin\r\n");
    }
    let bytes = body.map(|b| serde_json::to_vec(&b).unwrap_or_default()).unwrap_or_default();
    if !bytes.is_empty() {
        head += "Content-Type: application/json\r\n";
    }
    head += &format!("Content-Length: {}\r\n\r\n", bytes.len());
    let _ = s.write_all(head.as_bytes()).await;
    let _ = s.write_all(&bytes).await;
    let _ = s.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::is_extension_origin;

    #[test]
    fn only_extension_origins() {
        assert!(is_extension_origin("chrome-extension://abcdefghijklmnop"));
        assert!(is_extension_origin("moz-extension://1234-abcd"));
        assert!(!is_extension_origin("https://evil.example"));
        assert!(!is_extension_origin("chrome-extension://"));
        assert!(!is_extension_origin("chrome-extension://a/b"));
        assert!(!is_extension_origin("null"));
    }
}
