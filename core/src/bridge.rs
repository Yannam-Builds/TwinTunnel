//! The browser extension bridge on 127.0.0.1.
//!
//! Web pages can't use it: Host must be a loopback name (blocks DNS rebinding), an Origin, if sent,
//! must be an extension's, and POSTs must be JSON (which a page can't send cross-origin without a
//! preflight that only an extension's origin passes). Local programs send no Origin, so /add,
//! /confirm and /unpair also need the key of an approved pairing.
//!
//! An /add is only an offer: the download starts when the extension confirms it, while the browser
//! still holds its own copy. The extension cancels that copy once it hears the app took the download.
//! If that answer is lost, both can end up with it, and the extension tells the user.

use crate::download::{Downloads, Extra};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::{aead, agreement, digest, hmac, rand::{SecureRandom, SystemRandom}};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Plexo uses 19288-19290, so both can run side by side.
pub const PORTS: [u16; 3] = [19488, 19489, 19490];
pub const API: u32 = 2;
// A .torrent file arrives base64-encoded in the body.
const MAX_BODY: usize = 8 * 1024 * 1024;
pub(crate) const MAX_TORRENT: usize = 5 * 1024 * 1024;
const OFFER_LIFE: Duration = Duration::from_secs(15);
const PROBE_DEADLINE: Duration = Duration::from_secs(8);
const PAIR_LIFE: Duration = Duration::from_secs(90);
const PAIR_SAVING: u8 = 3;
const TICKET_LIFE: Duration = Duration::from_secs(15);
const MAX_TICKETS: usize = 256;
const MAX_CONNECTIONS: usize = 32;
const MAX_PENDING_OFFERS: usize = 32;
const MAX_OFFERS: usize = 512;

pub type OnOpen = Arc<dyn Fn(Open) -> bool + Send + Sync>;

pub enum Open {
    Magnet(String),
    Torrent(IncomingTorrent),
    Pair(PairApproval),
}

#[derive(Clone)]
pub struct PairApproval {
    id: String,
    code: String,
    made: Instant,
    answer: Arc<AtomicU8>,
}

impl PairApproval {
    pub fn id(&self) -> &str { &self.id }

    pub fn code(&self) -> &str { &self.code }

    pub fn remaining_ms(&self) -> u64 {
        PAIR_LIFE.saturating_sub(self.made.elapsed()).as_millis() as u64
    }

    pub fn pending(&self) -> bool {
        self.made.elapsed() < PAIR_LIFE && self.answer.load(Ordering::Acquire) == 0
    }

    pub fn decide(&self, approved: bool) {
        if self.made.elapsed() < PAIR_LIFE {
            let _ = self.answer.compare_exchange(0, if approved { 1 } else { 2 }, Ordering::AcqRel, Ordering::Acquire);
        }
    }
}

struct Pairing {
    id: String,
    made: Instant,
    commitment: [u8; 32],
    private: Option<agreement::EphemeralPrivateKey>,
    public: String,
    revealed: Option<([u8; 32], PairApproval)>,
}

impl Pairing {
    fn saving(&self) -> bool {
        self.revealed.as_ref().is_some_and(|(_, a)| a.answer.load(Ordering::Acquire) == PAIR_SAVING)
    }
}

#[derive(Deserialize)]
struct Sealed {
    id: String,
    ticket: String,
    #[serde(rename = "box")]
    data: String,
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    hex::decode_to_slice(text, &mut bytes).ok()?;
    Some(bytes)
}

fn mac(secret: &[u8], message: &str) -> [u8; 32] {
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret), message.as_bytes());
    let mut out = [0; 32];
    out.copy_from_slice(tag.as_ref());
    out
}

fn verifies(secret: &[u8], message: &str, proof: &str) -> bool {
    unhex::<32>(proof).is_some_and(|tag| hmac::verify(
        &hmac::Key::new(hmac::HMAC_SHA256, secret), message.as_bytes(), &tag,
    ).is_ok())
}

fn box_key(secret: &[u8; 32], label: &str) -> aead::LessSafeKey {
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &mac(secret, label)).unwrap())
}

fn seal(secret: &[u8; 32], label: &str, ticket: [u8; 12], path: &str, data: &mut Vec<u8>) -> Option<()> {
    box_key(secret, label).seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(ticket), aead::Aad::from(path.as_bytes()), data,
    ).ok()
}

fn unseal<'a>(secret: &[u8; 32], label: &str, ticket: [u8; 12], path: &str, data: &'a mut [u8]) -> Option<&'a [u8]> {
    box_key(secret, label).open_in_place(
        aead::Nonce::assume_unique_for_key(ticket), aead::Aad::from(path.as_bytes()), data,
    ).ok().map(|plain| &*plain)
}

/// Only files written by the bridge can be removed when an open is finished.
pub struct IncomingTorrent(std::path::PathBuf, usize);

impl IncomingTorrent {
    pub fn path(&self) -> &std::path::Path {
        &self.0
    }

    pub fn bytes(&self) -> usize {
        self.1
    }
}

impl Drop for IncomingTorrent {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
#[test]
fn dropping_an_incoming_torrent_only_removes_the_bridge_copy() {
    let dir = std::env::temp_dir().join(format!("tt-incoming-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let original = dir.join("original.torrent");
    let incoming = dir.join("incoming.torrent");
    std::fs::write(&original, b"example").unwrap();
    std::fs::copy(&original, &incoming).unwrap();
    drop(IncomingTorrent(incoming.clone(), 7));
    assert!(!incoming.exists());
    assert_eq!(std::fs::read(&original).unwrap(), b"example");
    std::fs::remove_file(original).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

/// Asks for a folder for a download that is already in the list, paused (its id is passed).
pub type Picker = Arc<dyn Fn(String) + Send + Sync>;

/// How long an answered confirmation is remembered, so asking again gets the same answer.
const REMEMBER: Duration = Duration::from_secs(600);

/// An offer on its way from the browser to the app. Confirming is safe to repeat: the first one
/// decides, and the others (sent because its answer got lost) wait for it and hear the same, for as
/// long as the app remembers it: `REMEMBER`, and not across a restart.
struct Handoff {
    made: Instant,
    owner: String,
    state: tokio::sync::Mutex<HandoffState>,
}

enum HandoffState {
    Offered(Offer),
    Answered(u16),
}

struct Offer {
    prepared: Option<crate::download::Record>,
    url: String,
    torrent: Option<Vec<u8>>,
    extra: Option<Extra>,
}

pub struct Bridge {
    downloads: Arc<Downloads>,
    on_open: OnOpen,
    picker: Option<Picker>,
    port: AtomicU16,
    /// Unix seconds of a paired extension's last request (0 = none this run, or it just unpaired).
    seen: AtomicI64,
    warned_legacy: AtomicBool,
    offers: Mutex<HashMap<String, Arc<Handoff>>>,
    pairing: Mutex<Option<Pairing>>,
    tickets: Mutex<HashMap<[u8; 12], (String, Instant)>>,
}

#[derive(Deserialize)]
struct AddReq {
    url: String,
    /// The link that was clicked, when the site sent the browser on to `url`.
    source: Option<String>,
    browser: Option<Extra>,
    #[serde(rename = "minBytes")]
    min_bytes: Option<u64>,
    /// A .torrent file the extension fetched itself (base64), when `url` points at one.
    torrent: Option<String>,
}

impl Bridge {
    /// Starts listening on the first free port. `on_open` is called with magnet links, which the
    /// app shows in its file picker.
    pub async fn start(downloads: Arc<Downloads>, on_open: Arc<dyn Fn(Open) + Send + Sync>) -> Arc<Bridge> {
        Self::start_with_picker(downloads, Arc::new(move |open| { on_open(open); true }), None).await
    }

    pub async fn start_with_picker(downloads: Arc<Downloads>, on_open: OnOpen, picker: Option<Picker>) -> Arc<Bridge> {
        let b = Arc::new(Bridge {
            downloads, on_open, picker, port: AtomicU16::new(0), seen: AtomicI64::new(0),
            warned_legacy: Default::default(), offers: Default::default(), pairing: Default::default(), tickets: Default::default(),
        });
        for p in PORTS {
            if let Ok(l) = TcpListener::bind(("127.0.0.1", p)).await {
                b.port.store(p, Ordering::Relaxed);
                let me = b.clone();
                tokio::spawn(async move {
                    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
                    let mut cleanup = tokio::time::interval(Duration::from_secs(5));
                    loop {
                        let (s, _) = tokio::select! {
                            socket = l.accept() => match socket {
                                Ok(socket) => socket,
                                Err(_) => {
                                    tokio::time::sleep(Duration::from_millis(100)).await;
                                    continue;
                                }
                            },
                            _ = cleanup.tick() => {
                                Self::prune_offers(&mut me.offers.lock().unwrap());
                                me.tickets.lock().unwrap().retain(|_, (_, made)| made.elapsed() < TICKET_LIFE);
                                let mut pairing = me.pairing.lock().unwrap();
                                if pairing.as_ref().is_some_and(|p| p.made.elapsed() >= PAIR_LIFE && !p.saving()) {
                                    *pairing = None;
                                }
                                continue;
                            }
                        };
                        let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
                        let me = me.clone();
                        tokio::spawn(async move {
                            let _slot = slot;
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
                if i + 4 > 16 * 1024 { return; }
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
            let method = it.next().unwrap_or("");
            let target = it.next().unwrap_or("/");
            let path = if target == "/ping?api=2" { "/ping-v2" } else { target.split('?').next().unwrap_or("/") };
            (method.to_string(), path.to_string())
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
            if !header("content-type").is_some_and(|v| {
                v.split(';').next().is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
            }) {
                return reply(&mut s, 415, cors.as_deref(), None).await;
            }
            let len: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
            if len > if path == "/add" { MAX_BODY } else { 4096 } {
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

    fn key_path(&self, id: &str) -> Option<std::path::PathBuf> {
        unhex::<16>(id)?;
        Some(self.downloads.engine.dir.join(format!("browser-pair-{id}")))
    }

    fn paired_key(&self, id: &str) -> Option<[u8; 32]> {
        use std::io::Read;
        let path = self.key_path(id)?;
        let metadata = std::fs::metadata(&path).ok()?;
        if !metadata.is_file() || metadata.len() != 32 { return None; }
        let mut key = [0; 32];
        std::fs::File::open(path).ok()?.read_exact(&mut key).ok()?;
        Some(key)
    }

    fn pair(&self, path: &str, body: &[u8]) -> Option<(u16, Option<Value>)> {
        if self.downloads.engine.frozen.load(Ordering::SeqCst) {
            return Some((403, None));
        }
        let body: Value = serde_json::from_slice(body).ok()?;
        if path == "/pair" {
            let commitment = unhex::<32>(body["commitment"].as_str()?)?;
            let mut pending = self.pairing.lock().unwrap();
            if pending.as_ref().is_some_and(|p| p.saving() || (p.made.elapsed() < PAIR_LIFE
                && p.revealed.as_ref().is_none_or(|(_, a)| a.answer.load(Ordering::Acquire) != 2))) {
                return Some((409, None));
            }
            // Both sides commit to their public key before either side reveals it.
            let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new()).ok()?;
            let public = private.compute_public_key().ok()?;
            let id = uuid::Uuid::new_v4().simple().to_string();
            let response = json!({ "id": id, "commitment": hex::encode(digest::digest(&digest::SHA256, public.as_ref()).as_ref()) });
            *pending = Some(Pairing { id, made: Instant::now(), commitment, private: Some(private), public: hex::encode(public.as_ref()), revealed: None });
            return Some((200, Some(response)));
        }

        let id = body["id"].as_str()?;
        let mut pending = self.pairing.lock().unwrap();
        let Some(p) = pending.as_mut().filter(|p| p.id == id) else {
            drop(pending);
            if path == "/pair/status" {
                if let Some(key) = self.paired_key(id) {
                    return Some((200, Some(json!({ "proof": hex::encode(mac(&key, &format!("paired:{id}"))) }))));
                }
            }
            return Some((410, None));
        };
        if p.made.elapsed() >= PAIR_LIFE {
            return Some((410, None));
        }
        if path == "/pair/reveal" {
            let peer = unhex::<65>(body["public"].as_str()?)?;
            if digest::digest(&digest::SHA256, &peer).as_ref() != p.commitment.as_slice() {
                return Some((403, None));
            }
            let private = p.private.take()?;
            let other = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, peer);
            let key = agreement::agree_ephemeral(private, &other, |key| mac(key, "TwinTunnel bridge v2")).ok()?;
            let code = hex::encode_upper(&mac(&key, "pair code")[..4]);
            let approval = PairApproval { id: id.into(), code, made: p.made, answer: Arc::new(AtomicU8::new(0)) };
            p.revealed = Some((key, approval.clone()));
            let result = json!({ "public": p.public, "expiresIn": approval.remaining_ms() });
            drop(pending);
            if !(self.on_open)(Open::Pair(approval)) {
                let mut pending = self.pairing.lock().unwrap();
                if pending.as_ref().is_some_and(|p| p.id == id) {
                    *pending = None;
                }
                return Some((503, None));
            }
            return Some((200, Some(result)));
        }
        let Some((key, approval)) = &p.revealed else { return Some((202, None)) };
        match approval.answer.load(Ordering::Acquire) {
            0 | PAIR_SAVING => Some((202, None)),
            1 => {
                let path = self.key_path(id)?;
                let key = *key;
                let answer = approval.answer.clone();
                answer.store(PAIR_SAVING, Ordering::Release);
                drop(pending);
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let Ok(mut file) = options.open(&path) else {
                    answer.store(1, Ordering::Release);
                    return Some((503, None));
                };
                if file.write_all(&key).and_then(|_| file.sync_all()).is_err() {
                    drop(file);
                    let _ = std::fs::remove_file(path);
                    answer.store(1, Ordering::Release);
                    return Some((503, None));
                }
                drop(file);
                *self.pairing.lock().unwrap() = None;
                let proof = hex::encode(mac(&key, &format!("paired:{id}")));
                Some((200, Some(json!({ "proof": proof }))))
            }
            _ => Some((403, None)),
        }
    }

    fn probe(&self, body: &[u8]) -> Option<Value> {
        let body: Value = serde_json::from_slice(body).ok()?;
        let id = body["id"].as_str()?;
        let nonce = body["nonce"].as_str()?;
        unhex::<16>(nonce)?;
        let key = self.paired_key(id)?;
        if !verifies(&key, &format!("client:{nonce}"), body["proof"].as_str()?) {
            return None;
        }
        let mut tickets = self.tickets.lock().unwrap();
        tickets.retain(|_, (_, made)| made.elapsed() < TICKET_LIFE);
        if tickets.len() >= MAX_TICKETS { return None; }
        let mut ticket = [0; 12];
        SystemRandom::new().fill(&mut ticket).ok()?;
        if tickets.contains_key(&ticket) { return None; }
        tickets.insert(ticket, (id.to_string(), Instant::now()));
        let ticket = hex::encode(ticket);
        self.touch();
        Some(json!({ "proof": hex::encode(mac(&key, &format!("server:{nonce}:{ticket}"))), "ticket": ticket }))
    }

    async fn route(&self, method: &str, path: &str, body: &[u8]) -> (u16, Option<Value>) {
        match (method, path) {
            ("GET", "/ping" | "/ping-v2") => {
                let mut status = json!({ "app": "twintunnel", "version": env!("CARGO_PKG_VERSION"), "api": API });
                if path == "/ping" {
                    self.warn_legacy();
                    status["message"] = json!("Update the TwinTunnel extension.");
                }
                (200, Some(status))
            }
            ("POST", "/pair" | "/pair/reveal" | "/pair/status") => self.pair(path, body).unwrap_or((400, None)),
            ("POST", "/probe") => self.probe(body).map_or((403, None), |out| (200, Some(out))),
            ("POST", "/add" | "/confirm" | "/unpair") => self.authenticated(path, body).await,
            _ => (404, None),
        }
    }

    fn warn_legacy(&self) {
        if !self.warned_legacy.swap(true, Ordering::Relaxed) {
            self.downloads.engine.emit("info", "Update the TwinTunnel browser extension. Downloads will stay in your browser.");
        }
    }

    async fn authenticated(&self, path: &str, body: &[u8]) -> (u16, Option<Value>) {
        let Ok(request) = serde_json::from_slice::<Sealed>(body) else {
            self.warn_legacy();
            return (426, Some(json!({ "message": "Update the TwinTunnel extension." })));
        };
        let Some(ticket) = unhex::<12>(&request.ticket) else { return (403, None) };
        if !self.tickets.lock().unwrap().get(&ticket).is_some_and(|(id, made)| *id == request.id && made.elapsed() < TICKET_LIFE) {
            return (403, None);
        }
        let Some(key) = self.paired_key(&request.id) else { return (403, None) };
        let Ok(mut bytes) = STANDARD.decode(request.data) else { return (403, None) };
        let Some(plain) = unseal(&key, "request", ticket, path, &mut bytes) else { return (403, None) };
        if self.tickets.lock().unwrap().remove(&ticket).is_none() {
            return (403, None);
        }
        self.touch();
        let (code, out) = self.handoff(path, &request.id, plain).await;
        let mut answer = json!({ "code": code, "out": out }).to_string().into_bytes();
        if seal(&key, "response", ticket, path, &mut answer).is_none() {
            return (422, None);
        }
        (200, Some(json!({ "box": STANDARD.encode(answer) })))
    }

    async fn handoff(&self, path: &str, owner: &str, body: &[u8]) -> (u16, Option<Value>) {
        match path {
            "/add" => {
                let Ok(req) = serde_json::from_slice::<AddReq>(body) else { return (400, None) };
                self.add(req, owner).await
            }
            "/confirm" => {
                let token = serde_json::from_slice::<Value>(body).ok().and_then(|v| v.get("token")?.as_str().map(String::from));
                let Some(handoff) = token.and_then(|t| self.offers.lock().unwrap().get(&t).cloned()) else { return (410, None) };
                if handoff.owner != owner { return (403, None); }
                let mut state = handoff.state.lock().await;
                let code = match &*state {
                    HandoffState::Answered(code) => *code,
                    HandoffState::Offered(_) if handoff.made.elapsed() > OFFER_LIFE => 410,
                    HandoffState::Offered(offer) => tokio::time::timeout(Duration::from_secs(15), self.take(offer)).await.unwrap_or(422),
                };
                *state = HandoffState::Answered(code);
                (code, (code == 200).then(|| json!({})))
            }
            "/unpair" => (self.unpair(owner).await, None),
            _ => (404, None),
        }
    }

    /// Forgets a browser at its own request. 200 means its key is deleted, so nothing it sends
    /// from now on is accepted.
    async fn unpair(&self, id: &str) -> u16 {
        // A restore must not bring the key back right after this says it's gone.
        let Ok(_operation) = tokio::time::timeout(PROBE_DEADLINE, self.downloads.engine.restore_lock.read()).await else {
            return 422;
        };
        if self.downloads.engine.frozen.load(Ordering::SeqCst) {
            return 422;
        }
        let Some(path) = self.key_path(id) else { return 403 };
        if std::fs::remove_file(path).is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound) {
            return 503;
        }
        self.tickets.lock().unwrap().retain(|_, (owner, _)| owner.as_str() != id);
        self.offers.lock().unwrap().retain(|_, h| h.owner != id);
        self.seen.store(0, Ordering::Relaxed);
        200
    }

    /// Takes a confirmed offer. 200 means the app has it for good: it's in the list, or in the
    /// file picker's queue.
    async fn take(&self, offer: &Offer) -> u16 {
        let Ok(_operation) = tokio::time::timeout(PROBE_DEADLINE, self.downloads.engine.restore_lock.read()).await else {
            return 422;
        };
        if self.downloads.engine.frozen.load(Ordering::SeqCst) {
            return 422;
        }
        if let Some(bytes) = &offer.torrent {
            let path = self.downloads.engine.dir.join("torrents").join(format!("incoming-{}.torrent", uuid::Uuid::new_v4()));
            let file = IncomingTorrent(path, bytes.len());
            if std::fs::create_dir_all(file.path().parent().unwrap()).and_then(|_| std::fs::write(file.path(), bytes)).is_err() {
                return 422;
            }
            return if (self.on_open)(Open::Torrent(file)) { 200 } else { 422 };
        }
        if offer.url.starts_with("magnet:") {
            return if (self.on_open)(Open::Magnet(offer.url.clone())) { 200 } else { 422 };
        }
        let pick = self.picker.as_ref().filter(|_| self.downloads.engine.settings().ask_download_folder);
        let Some(prepared) = &offer.prepared else { return 422 };
        // List a held download before opening the folder chooser.
        let added = self.downloads.accept_browser(prepared.clone(), offer.extra.clone(), pick.is_some()).await;
        match (added, pick) {
            (Ok((id, held)), pick) => {
                if let Some(pick) = pick.filter(|_| held) {
                    pick(id);
                }
                200
            }
            (Err(e), _) => {
                tracing::warn!("browser download failed to start: {}", crate::download::redact(&format!("{e:#}")));
                422
            }
        }
    }

    async fn add(&self, req: AddReq, owner: &str) -> (u16, Option<Value>) {
        if self.downloads.engine.frozen.load(Ordering::SeqCst) {
            return (422, None);
        }
        let url = req.url.trim().to_string();
        if let Some(b64) = req.torrent {
            let bytes = match STANDARD.decode(b64.trim()) {
                Ok(b) if b.len() <= MAX_TORRENT && librqbit::torrent_from_bytes(&b).is_ok() => b,
                _ => return (400, None),
            };
            return self.offer(owner, Offer { url, torrent: Some(bytes), extra: None, prepared: None });
        }
        let magnet = url.starts_with("magnet:");
        if magnet && librqbit::Magnet::parse(&url).ok().and_then(|m| m.as_id20()).is_none() {
            return (400, None);
        }
        if !magnet && !(url.starts_with("http://") || url.starts_with("https://")) {
            return (400, None);
        }
        let extra = match req.browser {
            Some(extra) => match extra.checked() {
                Some(extra) => Some(extra),
                None => return (422, None),
            },
            None => None,
        };
        let prepared = if magnet {
            None
        } else {
            // Ask through the current routes before offering the download to TwinTunnel.
            match tokio::time::timeout(PROBE_DEADLINE, self.downloads.probe_browser(req.source.as_deref().filter(|s| s.starts_with("http://") || s.starts_with("https://")).unwrap_or(&url), &url, extra.as_ref())).await {
                Ok(Ok(rec)) if !matches!((req.min_bytes, rec.total), (Some(min), Some(total)) if total < min) => Some(rec),
                _ => return (422, None),
            }
        };
        self.offer(owner, Offer { url, torrent: None, extra, prepared })
    }

    fn prune_offers(offers: &mut HashMap<String, Arc<Handoff>>) {
        offers.retain(|_, h| {
            match h.state.try_lock() {
                Ok(s) if matches!(*s, HandoffState::Offered(_)) => h.made.elapsed() < OFFER_LIFE,
                Ok(_) => h.made.elapsed() < REMEMBER,
                Err(_) => true,
            }
        });
    }

    fn offer(&self, owner: &str, offer: Offer) -> (u16, Option<Value>) {
        let token = uuid::Uuid::new_v4().simple().to_string();
        let mut offers = self.offers.lock().unwrap();
        Self::prune_offers(&mut offers);
        if offers.len() >= MAX_OFFERS || offers.values().filter(|h| {
            h.state.try_lock().map_or(true, |s| matches!(*s, HandoffState::Offered(_)))
        }).count() >= MAX_PENDING_OFFERS {
            return (429, None);
        }
        offers.insert(token.clone(), Arc::new(Handoff {
            made: Instant::now(), owner: owner.to_string(), state: tokio::sync::Mutex::new(HandoffState::Offered(offer)),
        }));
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
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        410 => "Gone",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        426 => "Upgrade Required",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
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
    use super::*;

    async fn bridge(on_open: OnOpen) -> (Bridge, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("tt-handoff-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), br#"{"listen":"127.0.0.1:0"}"#).unwrap();
        let downloads = Downloads::start(crate::engine::Engine::start(&dir).await.unwrap()).await.unwrap();
        (Bridge {
            downloads, on_open, picker: None, port: AtomicU16::new(0), seen: AtomicI64::new(0),
            warned_legacy: Default::default(), offers: Default::default(), pairing: Default::default(), tickets: Default::default(),
        }, dir)
    }

    #[tokio::test]
    async fn confirming_twice_takes_it_once_and_answers_the_same() {
        let opened = Arc::new(AtomicU16::new(0));
        let o = opened.clone();
        let (b, dir) = bridge(Arc::new(move |_| { o.fetch_add(1, Ordering::Relaxed); true })).await;
        let (_, body) = b.offer("browser", Offer { url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into(), torrent: None, extra: None, prepared: None });
        let body = body.unwrap().to_string();
        assert_eq!(b.handoff("/confirm", "other", body.as_bytes()).await.0, 403);
        let (first, again) = tokio::join!(b.handoff("/confirm", "browser", body.as_bytes()), b.handoff("/confirm", "browser", body.as_bytes()));
        assert_eq!((first.0, again.0), (200, 200));
        assert_eq!(b.handoff("/confirm", "browser", body.as_bytes()).await.0, 200);
        assert_eq!(opened.load(Ordering::Relaxed), 1);
        assert_eq!(b.handoff("/confirm", "browser", br#"{"token":"made-up"}"#).await.0, 410);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_rejected_open_is_not_acknowledged_and_drops_its_file() {
        let (b, dir) = bridge(Arc::new(|open| {
            assert!(matches!(open, Open::Torrent(_)));
            false
        })).await;
        let (_, body) = b.offer("browser", Offer { url: "https://example.invalid/synthetic.torrent".into(), torrent: Some(b"de".to_vec()), extra: None, prepared: None });
        let body = body.unwrap().to_string();
        assert_eq!(b.handoff("/confirm", "browser", body.as_bytes()).await.0, 422);
        assert!(std::fs::read_dir(dir.join("torrents")).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_download_that_cannot_start_stays_with_the_browser() {
        let (b, dir) = bridge(Arc::new(|_| false)).await;
        // no network is up, so it can't be taken: refused, and refused again when asked again
        let url = "https://example.invalid/synthetic.bin";
        let prepared = crate::download::new_record(crate::download::Kind::Http, url, "synthetic.bin".into(), &dir);
        let (_, body) = b.offer("browser", Offer { url: url.into(), torrent: None, extra: None, prepared: Some(prepared) });
        let body = body.unwrap().to_string();
        assert_eq!(b.handoff("/confirm", "browser", body.as_bytes()).await.0, 422);
        assert_eq!(b.handoff("/confirm", "browser", body.as_bytes()).await.0, 422);
        assert!(b.downloads.list().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_refused_prompt_releases_the_pairing_immediately() {
        let (b, dir) = bridge(Arc::new(|open| {
            assert!(matches!(open, Open::Pair(_)));
            false
        })).await;
        let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new()).unwrap();
        let public = private.compute_public_key().unwrap();
        let commitment = hex::encode(digest::digest(&digest::SHA256, public.as_ref()).as_ref());
        let start = json!({ "commitment": commitment }).to_string();
        let (_, pair) = b.route("POST", "/pair", start.as_bytes()).await;
        let pair = pair.unwrap();
        let id = pair["id"].as_str().unwrap();
        let reveal = json!({ "id": id, "public": hex::encode(public.as_ref()) }).to_string();
        assert_eq!(b.route("POST", "/pair/reveal", reveal.as_bytes()).await.0, 503);
        assert_eq!(b.route("POST", "/pair/status", json!({ "id": id }).to_string().as_bytes()).await.0, 410);
        assert_eq!(b.route("POST", "/pair", start.as_bytes()).await.0, 200);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn pairing_requires_approval_and_tickets_are_bound_to_one_request() {
        let prompt = Arc::new(Mutex::new(None));
        let out = prompt.clone();
        let (b, dir) = bridge(Arc::new(move |open| {
            if let Open::Pair(approval) = open { *out.lock().unwrap() = Some(approval); }
            true
        })).await;
        let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new()).unwrap();
        let public = private.compute_public_key().unwrap();
        let commitment = hex::encode(digest::digest(&digest::SHA256, public.as_ref()).as_ref());
        let (_, pair) = b.route("POST", "/pair", json!({ "commitment": commitment }).to_string().as_bytes()).await;
        let pair = pair.unwrap();
        let id = pair["id"].as_str().unwrap();
        let (_, peer) = b.route("POST", "/pair/reveal", json!({ "id": id, "public": hex::encode(public.as_ref()) }).to_string().as_bytes()).await;
        let public = unhex::<65>(peer.unwrap()["public"].as_str().unwrap()).unwrap();
        assert_eq!(pair["commitment"], hex::encode(digest::digest(&digest::SHA256, &public).as_ref()));
        let key = agreement::agree_ephemeral(private, &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, public), |s| mac(s, "TwinTunnel bridge v2")).unwrap();
        let status = json!({ "id": id }).to_string();
        assert_eq!(b.route("POST", "/pair/status", status.as_bytes()).await.0, 202);
        let approval = prompt.lock().unwrap().take().unwrap();
        assert_eq!(approval.code(), hex::encode_upper(&mac(&key, "pair code")[..4]));
        approval.decide(true);
        let key_path = b.key_path(id).unwrap();
        std::fs::create_dir(&key_path).unwrap();
        assert_eq!(b.route("POST", "/pair/status", status.as_bytes()).await.0, 503);
        std::fs::remove_dir(key_path).unwrap();
        let (_, approved) = b.route("POST", "/pair/status", status.as_bytes()).await;
        assert!(verifies(&key, &format!("paired:{id}"), approved.unwrap()["proof"].as_str().unwrap()));
        let nonce = hex::encode([1; 16]);
        let probe = json!({ "id": id, "nonce": nonce, "proof": hex::encode(mac(&key, &format!("client:{nonce}"))) }).to_string();
        let proof = b.probe(probe.as_bytes()).unwrap();
        let ticket = proof["ticket"].as_str().unwrap();
        assert!(verifies(&key, &format!("server:{nonce}:{ticket}"), proof["proof"].as_str().unwrap()));
        let ticket_bytes = unhex(ticket).unwrap();
        let mut data = br#"{"url":"magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567"}"#.to_vec();
        seal(&key, "request", ticket_bytes, "/add", &mut data).unwrap();
        let wire = json!({ "ticket": ticket, "id": id, "box": STANDARD.encode(data) }).to_string();
        assert_eq!(b.route("POST", "/confirm", wire.as_bytes()).await.0, 403);
        let (code, answer) = b.route("POST", "/add", wire.as_bytes()).await;
        assert_eq!(code, 200);
        let mut bytes = STANDARD.decode(answer.unwrap()["box"].as_str().unwrap()).unwrap();
        let plain = unseal(&key, "response", ticket_bytes, "/add", &mut bytes).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(plain).unwrap()["code"], 200);
        assert_eq!(b.route("POST", "/add", wire.as_bytes()).await.0, 403);
        assert_eq!(b.route("POST", "/add", br#"{"url":"https://example.invalid"}"#).await.0, 426);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn unpairing_needs_the_key_and_ends_later_requests() {
        let (b, dir) = bridge(Arc::new(|_| false)).await;
        let (id, other) = ("0".repeat(32), "1".repeat(32));
        let (key, other_key) = ([7u8; 32], [8u8; 32]);
        std::fs::write(b.key_path(&id).unwrap(), key).unwrap();
        std::fs::write(b.key_path(&other).unwrap(), other_key).unwrap();
        let ticket = |id: &str, key: &[u8; 32]| -> Option<[u8; 12]> {
            let nonce = hex::encode([1; 16]);
            let body = json!({ "id": id, "nonce": nonce, "proof": hex::encode(mac(key, &format!("client:{nonce}"))) }).to_string();
            let answer = b.probe(body.as_bytes())?;
            unhex::<12>(answer["ticket"].as_str()?)
        };
        let wire = |id: &str, key: &[u8; 32], ticket: [u8; 12]| {
            let mut data = b"{}".to_vec();
            seal(key, "request", ticket, "/unpair", &mut data).unwrap();
            json!({ "id": id, "ticket": hex::encode(ticket), "box": STANDARD.encode(data) }).to_string()
        };
        let first = ticket(&id, &key).unwrap();
        let spare = ticket(&id, &key).unwrap();
        b.offer(&id, Offer { url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into(), torrent: None, extra: None, prepared: None });

        // another browser's key can't remove this one
        assert_eq!(b.route("POST", "/unpair", wire(&id, &other_key, first).as_bytes()).await.0, 403);
        assert_eq!(b.route("POST", "/unpair", wire(&other, &other_key, first).as_bytes()).await.0, 403);
        assert!(b.paired_key(&id).is_some());

        let (code, answer) = b.route("POST", "/unpair", wire(&id, &key, first).as_bytes()).await;
        assert_eq!(code, 200);
        let mut bytes = STANDARD.decode(answer.unwrap()["box"].as_str().unwrap()).unwrap();
        let plain = unseal(&key, "response", first, "/unpair", &mut bytes).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(plain).unwrap()["code"], 200);

        assert!(b.paired_key(&id).is_none());
        assert!(b.offers.lock().unwrap().is_empty());
        assert_eq!(b.route("POST", "/unpair", wire(&id, &key, spare).as_bytes()).await.0, 403);
        assert!(ticket(&id, &key).is_none());
        assert!(ticket(&other, &other_key).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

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
