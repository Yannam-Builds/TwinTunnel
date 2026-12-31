// @personal-begin
use crate::transfers::{array, hit_key, http_url, safe_hit, string, torrent_source};
// @personal-end
// @public: use crate::transfers::{array, http_url, string, torrent_source};
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct Action(pub &'static str, pub Value);

pub(crate) const NETWORK_ORDER_STALE: &str =
    "A network is no longer available. Try reordering again.";

pub(crate) fn network_ids(state: &Value) -> Vec<String> {
    array(state, "links")
        .iter()
        .filter_map(|link| link["id"].as_str().map(str::to_owned))
        .collect()
}

pub(crate) fn sort_networks(state: &mut Value, order: &[String]) {
    if let Some(links) = state.get_mut("links").and_then(Value::as_array_mut) {
        links.sort_by_key(|link| {
            order
                .iter()
                .position(|id| link["id"] == id.as_str())
                .unwrap_or(order.len())
        });
    }
}

pub(crate) fn reordered_networks(
    ids: &[String],
    args: &Value,
) -> Result<Option<Vec<String>>, &'static str> {
    let index = |key| ids.iter().position(|id| args[key] == id.as_str());
    let source = index("id").ok_or(NETWORK_ORDER_STALE)?;
    let target = index("target").ok_or(NETWORK_ORDER_STALE)?;
    if source == target {
        return Ok(None);
    }
    let mut reordered = ids.to_vec();
    let moved = reordered.remove(source);
    reordered.insert(target, moved);
    Ok(Some(reordered))
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DesktopTheme {
    Classic,
    #[default]
    Midnight,
}

impl DesktopTheme {
    pub(crate) fn parse(key: &str) -> Option<Self> {
        match key {
            "classic" => Some(Self::Classic),
            "midnight" => Some(Self::Midnight),
            _ => None,
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Midnight => "midnight",
        }
    }

    pub(crate) fn from_state(state: &Value) -> Self {
        state["desktopTheme"]
            .as_str()
            .and_then(Self::parse)
            .unwrap_or_default()
    }
}

pub const DEFAULT_FOLDER: &str = r"C:\Preview\Downloads\TwinTunnel";
pub const VIDEO_FOLDER: &str = r"C:\Preview\Videos\TwinTunnel";
const MIB: u64 = 1 << 20;
const HISTORY: usize = 120;
const LINKS: [&str; 2] = ["ethernet", "wifi"];
const URL_PREFIX: &str = "https://downloads.example.invalid/";

fn preview_locations() -> Value {
    json!({"ethernet": {"country": "CH"}, "wifi": {"country": "GB"}})
}

pub struct Demo {
    pub state: Value,
    fixture_link_ids: Vec<String>,
    last_tick: Instant,
    sample: u64,
    next_id: u64,
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn link(i: usize, down: u64, up: u64) -> Value {
    let (name, kind, color, used, limit, active) = if i == 0 {
        (
            "Ethernet",
            "ethernet",
            "#60a5fa",
            12_475_000_000u64,
            250_000_000_000u64,
            8,
        )
    } else {
        (
            "Wi-Fi",
            "wifi",
            "#f472b6",
            6_810_000_000u64,
            40_000_000_000u64,
            5,
        )
    };
    json!({
        "id": LINKS[i], "name": name, "adapter": name, "adapterKind": kind, "adapterIp": null,
        "vpn": true, "provider": "Cloudflare WARP", "color": color, "weight": 1,
        "enabled": true, "enabledInSettings": true, "temporarilyPaused": false, "state": { "kind": "up" },
        "usable": true, "active": active, "total": active * 4, "failures": 0, "down": down, "up": up,
        "downTotal": used - 100 * MIB, "upTotal": 100 * MIB, "endpoint": null, "handshakeAgeSec": null,
        "priority": "balanced", "downMbps": null, "upMbps": null, "hotspot": false, "pauseUntil": null,
        "budget": { "used": used, "limit": limit, "resetDay": 1, "nextReset": null, "blocked": false,
            "broken": false, "shared": 1, "mobile": false }
    })
}

fn rates(sample: u64, i: usize) -> (u64, u64) {
    // Different cycles keep both connections visually distinct without a random source.
    let values = if i == 0 {
        (17, 7, 37, 19, 320)
    } else {
        (8, 11, 23, 13, 180)
    };
    let (base, phase, cycle, spread, upload) = values;
    let wave = (sample + phase) % cycle;
    let peak = wave.min(cycle - wave);
    let bump = if (sample + 3 * i as u64) % 29 > 23 {
        4
    } else {
        0
    };
    (
        (base * 10 + peak * spread / 2 + bump * 10) * MIB / 10,
        (upload + peak * 16) * 1024,
    )
}

fn snapshot(t: u64, down: [u64; 2], up: [u64; 2]) -> Value {
    json!({
        "t": t,
        "down": { "ethernet": down[0], "wifi": down[1] },
        "up": { "ethernet": up[0], "wifi": up[1] }
    })
}

pub(crate) fn can_set_download_networks(item: &Value) -> bool {
    matches!(string(item, "status"), "paused" | "failed" | "done")
}

fn validate_download_networks(state: &Value, networks: &[Value]) -> Result<(), String> {
    if networks
        .iter()
        .any(|id| !array(state, "links").iter().any(|link| link["id"] == *id))
    {
        return Err(
            "A selected network was removed. Choose another network or All networks.".to_owned(),
        );
    }
    Ok(())
}

fn demo_download(
    id: &str,
    name: &str,
    source: &str,
    dir: &str,
    at: u64,
    status: &str,
    (done, total): (u64, u64),
) -> Value {
    let kind = if torrent_source(source) {
        "torrent"
    } else {
        "http"
    };
    json!({
        "id": id, "kind": kind, "name": name, "source": source, "dir": dir, "status": status, "error": null,
        "total": total, "done": done, "rate": if status == "running" { 8 * MIB } else { 0 },
        "peers": if kind == "torrent" && status == "running" { 12 } else { 0 }, "eta_sec": null,
        "networks": [], "per_link": {}, "ranges": kind == "http", "added": at, "up_rate": 0, "uploaded": 0,
        "ratio": 0, "down_limit": 0, "up_limit": 0, "ratio_limit": null, "queue_pos": null,
        "wait": null, "retry_in": null, "attempts": 0, "needs_link": false, "sha256": null,
        "checksum_failed": false, "ratio_reached": false, "hold": null
    })
}

fn demo_app(id: &str, name: &str, binary: &str, networks: &[&str], fallback: bool) -> Value {
    json!({
        "id": id, "name": name, "path": format!(r"C:\Preview\Apps\{binary}"),
        "networks": networks, "fallback": fallback, "children": false, "enabled": true,
        "running": false, "active": 0, "down": 0, "up": 0, "total": 0, "by": {}, "error": null
    })
}

// @personal-begin
struct CatalogItem(&'static str, &'static str, u64, u64);

const CATALOG: [CatalogItem; 6] = [
    CatalogItem("Big Buck Bunny", "movies", 276 * MIB, 138),
    CatalogItem("Blender 4.5 LTS for Windows", "apps", 396 * MIB, 82),
    CatalogItem("Fedora 43 Workstation", "apps", 2_730 * MIB, 74),
    CatalogItem("Sintel", "movies", 553 * MIB, 59),
    CatalogItem("Debian 13 netinst", "apps", 783 * MIB, 43),
    CatalogItem("Project Gutenberg book collection", "books", 148 * MIB, 28),
];

fn catalog_hit(i: usize) -> Value {
    let item = &CATALOG[i];
    let hash = format!("{:040x}", i + 1);
    json!({
        "provider": "Offline catalog", "providerId": "preview", "name": item.0,
        "magnet": format!("magnet:?xt=urn:btih:{hash}"), "magnetPage": null, "infoHash": hash,
        "size": item.2, "seeders": item.3, "peers": item.3 / 6, "uploaded": null, "category": item.1,
        "details": null
    })
}
// @personal-end

impl Default for Demo {
    fn default() -> Self {
        let now = unix_ms();
        let history: Vec<Value> = (0..HISTORY as u64)
            .map(|i| {
                let (d0, u0) = rates(i, 0);
                let (d1, u1) = rates(i, 1);
                snapshot(
                    now.saturating_sub((HISTORY as u64 - 1 - i) * 1_000),
                    [d0, d1],
                    [u0, u1],
                )
            })
            .collect();
        let (d0, u0) = rates(HISTORY as u64 - 1, 0);
        let (d1, u1) = rates(HISTORY as u64 - 1, 1);
        // @personal-begin
        let magnet = catalog_hit(2)["magnet"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        // @personal-end
        // @public: let magnet = format!("magnet:?xt=urn:btih:{:040x}", 3);
        Self {
            state: json!({
                "links": [link(0, d0, u0), link(1, d1, u1)], "adapters": [
                    { "name": "Ethernet", "description": "Ethernet adapter", "ipv4": "", "kind": "ethernet", "gateway": true, "used": true },
                    { "name": "Wi-Fi", "description": "Wireless adapter", "ipv4": "", "kind": "wifi", "gateway": true, "used": true },
                    { "name": "Phone tethering", "description": "USB network adapter", "ipv4": "", "kind": "ethernet", "gateway": true, "used": false }
                ],
                "settings": {
                    "listen": "127.0.0.1:1080", "allowDirect": false, "downloadDir": DEFAULT_FOLDER,
                    "askDownloadFolder": false, "useMpv": false, "preventSleep": false, "temporarySpeed": null,
                    "temporarySpeedUntil": null, "downloadFree": null, "systemWide": false, "torrentDownLimit": 0,
                    "torrentUpLimit": 0, "maxActiveTorrents": 3, "seedRatio": null, "maxActiveHttp": 3,
                    "schedule": { "enabled": false, "days": [true,true,true,true,true,true,true], "start": 0, "end": 0 },
                    "slowMode": false, "slowLimit": MIB, "protectRealtime": false
                },
                "restoreNeedsRetry": false, "restartRequired": false, "backupInUse": false,
                "profiles": [], "rules": [], "proxyError": null, "history": history, "notice": null,
                "system": { "on": false, "admin": false, "error": null, "warning": null, "platform": "windows" },
                "apps": [
                    demo_app("browser", "Firefox", "firefox.exe", &LINKS, true),
                    demo_app("player", "Media player", "player.exe", &["ethernet"], false)
                ],
                "downloads": [
                    demo_download("active", "Fedora-Workstation-Live-43.iso", &magnet, DEFAULT_FOLDER, now.saturating_sub(154_000), "running", (1_608 * MIB, 2_730 * MIB)),
                    demo_download("paused", "Big Buck Bunny 4K.mp4", &format!("{URL_PREFIX}big-buck-bunny.mp4"), VIDEO_FOLDER, now.saturating_sub(245_000), "paused", (522 * MIB, 4_180 * MIB)),
                    demo_download("complete", "Blender-4.5-LTS-Windows.zip", &format!("{URL_PREFIX}blender.zip"), DEFAULT_FOLDER, now.saturating_sub(381_000), "done", (396 * MIB, 396 * MIB))
                ],
                "events": [
                    { "id": 3, "kind": "info", "msg": "Fedora Workstation started", "at": now.saturating_sub(8_000) },
                    { "id": 2, "kind": "up", "msg": "Wi-Fi is up (tunnel connected)", "at": now.saturating_sub(28_000) },
                    { "id": 1, "kind": "up", "msg": "Ethernet is up (tunnel connected)", "at": now.saturating_sub(46_000) }
                ],
                "routeLocations": preview_locations(),
                // @personal-begin
                "search": {
                    "hits": [], "errors": [], "asked": [],
                    "searched": false, "settings": preview_search_settings()
                },
                // @personal-end
                "transfer": {}
            }),
            fixture_link_ids: LINKS.into_iter().map(str::to_owned).collect(),
            last_tick: Instant::now(),
            sample: HISTORY as u64 - 1,
            next_id: 4,
        }
    }
}

fn by_id<'a>(rows: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    rows.as_array_mut()?
        .iter_mut()
        .find(|row| row["id"].as_str() == Some(id))
}

fn sync_link(link: &mut Value, now: u64) {
    let paused = link["pauseUntil"].as_u64().is_some_and(|until| until > now);
    if !paused {
        link["pauseUntil"] = Value::Null;
    }
    let enabled = link["enabledInSettings"].as_bool().unwrap_or(false) && !paused;
    let capped = link["budget"]["limit"]
        .as_u64()
        .is_some_and(|limit| link["budget"]["used"].as_u64().unwrap_or(0) >= limit);
    let usable = enabled && !capped;
    link["enabled"] = json!(enabled);
    link["temporarilyPaused"] = json!(paused);
    link["budget"]["blocked"] = json!(capped);
    link["state"]["kind"] = json!(if !enabled {
        "paused"
    } else if capped {
        "capped"
    } else {
        "up"
    });
    link["usable"] = json!(usable);
    if !usable {
        link["down"] = json!(0);
        link["up"] = json!(0);
        link["active"] = json!(0);
    }
}

fn bytes(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

impl Demo {
    pub fn tick(&mut self) {
        if self.last_tick.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_tick = Instant::now();
        self.step(unix_ms());
    }

    fn step(&mut self, now: u64) {
        self.sample += 1;
        let mut history_down = Map::new();
        let mut history_up = Map::new();
        for link in self.state["links"].as_array_mut().expect("demo links") {
            sync_link(link, now);
            if link["usable"] == true {
                let i = self
                    .fixture_link_ids
                    .iter()
                    .position(|id| link["id"] == id.as_str())
                    .unwrap_or_default();
                let (rate_down, rate_up) = rates(self.sample, i % 2);
                let allowance = link["budget"]["limit"]
                    .as_u64()
                    .unwrap_or(u64::MAX)
                    .saturating_sub(bytes(&link["budget"]["used"]));
                let down = rate_down.min(allowance);
                let up = rate_up.min(allowance - down);
                for (key, total, amount) in [("down", "downTotal", down), ("up", "upTotal", up)] {
                    link[key] = json!(amount);
                    link[total] = json!(bytes(&link[total]).saturating_add(amount));
                }
                link["budget"]["used"] = json!(bytes(&link["budget"]["used"])
                    .saturating_add(down)
                    .saturating_add(up));
                link["active"] = json!(3 + (self.sample + i as u64 * 2) % 8);
                link["total"] =
                    json!(bytes(&link["total"]).saturating_add((self.sample + i as u64) % 3));
                sync_link(link, now);
            }
            history_down.insert(string(link, "id").to_owned(), link["down"].clone());
            history_up.insert(string(link, "id").to_owned(), link["up"].clone());
        }

        let history = self.state["history"].as_array_mut().expect("demo history");
        if history.len() >= HISTORY {
            history.remove(0);
        }
        history.push(json!({"t":now,"down":history_down,"up":history_up}));
        self.tick_downloads(now);
        self.sync_apps();
    }

    fn sync_apps(&mut self) {
        let links: Vec<_> = array(&self.state, "links")
            .iter()
            .map(|link| (string(link, "id").to_owned(), link["usable"] == true))
            .collect();
        let whole_pc = self.state["system"]["on"] == true;
        for app in self.state["apps"].as_array_mut().expect("demo apps") {
            let enabled = app["enabled"] == true;
            let nets = array(app, "networks");
            let score = |id: &str| if id == "wifi" { 2 } else { 3 };
            let mut by: Map<_, _> = links
                .iter()
                .map(|(id, usable)| {
                    let active = enabled && *usable && nets.iter().any(|net| net == id.as_str());
                    (id.clone(), json!(if active { score(id) } else { 0 }))
                })
                .collect();
            let fallback =
                enabled && app["fallback"] == true && by.values().all(|count| count == 0);
            if fallback && whole_pc {
                for (id, usable) in &links {
                    if *usable {
                        by.insert(id.clone(), json!(score(id)));
                    }
                }
            }
            by.insert(String::new(), json!(u64::from(fallback && !whole_pc)));
            app["running"] = json!(enabled);
            app["active"] = json!(by.values().map(bytes).sum::<u64>());
            app["by"] = json!(by);
        }
    }

    fn notice(&mut self, text: impl Into<String>) {
        self.state["notice"] = json!(text.into());
    }

    fn event(&mut self, text: &str) {
        let events = self.state["events"].as_array_mut().expect("demo events");
        events.insert(
            0,
            json!({ "id": self.next_id, "kind": "info", "msg": text, "at": unix_ms() }),
        );
        self.next_id += 1;
        events.truncate(20);
    }

    pub fn apply(&mut self, Action(command, args): Action) {
        if command == "reorder_network" {
            match reordered_networks(&network_ids(&self.state), &args) {
                Ok(Some(order)) => {
                    sort_networks(&mut self.state, &order);
                    if self.state["notice"] == NETWORK_ORDER_STALE {
                        self.state["notice"] = Value::Null;
                    }
                }
                Ok(None) => {}
                Err(error) => self.notice(error),
            }
            return;
        }
        if command == "check_route_locations" {
            self.state["routeLocations"] = preview_locations();
            return;
        }
        if command == "set_desktop_theme" {
            if let Some(theme) = args["theme"].as_str().and_then(DesktopTheme::parse) {
                self.state["desktopTheme"] = json!(theme.key());
            }
            return;
        }
        if command == "transfer_ack" {
            ack_transfer(&mut self.state, &args);
            return;
        }
        if command == "transfer_notice" {
            self.notice(string(&args, "message"));
            return;
        }
        if let Some(result) = self.transfer_call(command, &args) {
            publish_transfer_result(&mut self.state, command, &args, result);
            return;
        }
        if let Some(result) = crate::shell_demo::apply(&mut self.state, command, &args) {
            let ids = network_ids(&self.state);
            self.fixture_link_ids.retain(|id| ids.contains(id));
            for id in ids {
                if !self.fixture_link_ids.contains(&id) {
                    self.fixture_link_ids.push(id);
                }
            }
            self.sync_apps();
            match result {
                Ok(Some(message)) | Err(message) => self.notice(message),
                Ok(None) => {}
            }
            return;
        }
        let id = args["id"].as_str().unwrap_or_default();
        let on = args["on"].as_bool().unwrap_or(false);
        let message = match command {
            "dismiss" => {
                self.state["notice"] = Value::Null;
                return;
            }
            "update_network" | "temporary_pause" | "set_budget" | "reset_budget" => {
                let Some(link) = by_id(&mut self.state["links"], id) else {
                    self.notice("Network not found.");
                    return;
                };
                let now = unix_ms();
                let name = link["name"].as_str().unwrap_or("Network").to_owned();
                match command {
                    "update_network" => {
                        let enabled = args["enabled"].as_bool().unwrap_or(false);
                        link["enabledInSettings"] = json!(enabled);
                        link["pauseUntil"] = Value::Null;
                    }
                    "temporary_pause" => {
                        let minutes = bytes(&args["minutes"]).min(1440);
                        link["pauseUntil"] = if minutes > 0 {
                            json!(now + minutes * 60_000)
                        } else {
                            Value::Null
                        };
                    }
                    "reset_budget" => link["budget"]["used"] = json!(0),
                    _ => {
                        let limit = match args.get("limitGb") {
                            Some(Value::Null) => Value::Null,
                            Some(v) => match v.as_f64() {
                                Some(n) if (0.000_000_001..=1_000_000.0).contains(&n) => {
                                    json!((n * 1e9).round() as u64)
                                }
                                _ => {
                                    self.notice("Enter a data limit above zero.");
                                    return;
                                }
                            },
                            None => {
                                self.notice("Choose a data limit or select no limit.");
                                return;
                            }
                        };
                        link["budget"]["limit"] = limit;
                        link["budget"]["resetDay"] =
                            json!(args["resetDay"].as_u64().unwrap_or(1).clamp(1, 28));
                    }
                }
                sync_link(link, now);
                let change = match command {
                    "set_budget" => "data limit saved",
                    "reset_budget" => "data usage reset",
                    "temporary_pause" if link["temporarilyPaused"] == true => {
                        "paused for 15 minutes"
                    }
                    "temporary_pause" => "temporary pause cleared",
                    _ if link["enabled"] == true => "enabled",
                    _ => "disabled",
                };
                self.sync_apps();
                let msg = format!("{name} {change}.");
                self.event(&msg);
                msg
            }
            "system_wide" => {
                if on
                    && !self.state["links"]
                        .as_array()
                        .expect("demo links")
                        .iter()
                        .any(|link| link["usable"] == true)
                {
                    self.notice("Enable a network first.");
                    return;
                }
                self.state["system"]["on"] = json!(on);
                self.state["settings"]["systemWide"] = json!(on);
                self.sync_apps();
                let msg = if on {
                    "Whole PC preview enabled."
                } else {
                    "Whole PC preview disabled."
                };
                self.event(msg);
                msg.into()
            }
            "enable_app_rule" => {
                let Some(app) = by_id(&mut self.state["apps"], id) else {
                    return;
                };
                app["enabled"] = json!(on);
                self.sync_apps();
                if on {
                    "Program rule enabled."
                } else {
                    "Program rule disabled."
                }
                .into()
            }
            "save_app_rule" => {
                let rule = &args["rule"];
                let Some(app) = by_id(
                    &mut self.state["apps"],
                    rule["id"].as_str().unwrap_or_default(),
                ) else {
                    return;
                };
                let valid = rule["networks"].as_array().is_some_and(|networks| {
                    !networks.is_empty()
                        && networks
                            .iter()
                            .all(|net| net.as_str().is_some_and(|id| LINKS.contains(&id)))
                });
                if !valid {
                    self.notice("Choose at least one network.");
                    return;
                }
                app["networks"] = rule["networks"].clone();
                app["fallback"] = json!(rule["fallback"] == true);
                self.sync_apps();
                "Program route saved.".into()
            }
            "set_download_categories" => {
                self.state["settings"]["organizeDownloads"] = json!(on);
                if let Some(rules) = args["rules"].as_str() {
                    self.state["settings"]["downloadCategories"] = json!(rules);
                }
                "Download organization updated.".into()
            }
            "set_ask_download_folder" => {
                self.state["settings"]["askDownloadFolder"] = json!(on);
                if on {
                    "The preview will ask where to save."
                } else {
                    "Downloads use the default preview folder."
                }
                .into()
            }
            "set_download_dir" => {
                let dir = args["dir"].as_str().unwrap_or(DEFAULT_FOLDER);
                if ![DEFAULT_FOLDER, VIDEO_FOLDER].contains(&dir) {
                    return;
                }
                self.state["settings"]["downloadDir"] = json!(dir);
                "Default download folder saved for this preview.".into()
            }
            "set_slow_mode" => {
                self.state["settings"]["slowMode"] = json!(on);
                if on {
                    "Slow mode on."
                } else {
                    "Slow mode off."
                }
                .into()
            }
            _ => return,
        };
        self.notice(message);
    }
}

// @personal-begin
fn preview_search_settings() -> Value {
    json!({
        "providers": [
            {"id":"preview","name":"Offline catalog","on":true,"nsfw":false,"categories":["all"],"note":"Sample titles bundled with this preview."},
            {"id":"preview-anime","name":"Offline anime catalog","on":false,"nsfw":false,"categories":["anime"]},
            {"id":"preview-adult","name":"Offline adult category","on":false,"nsfw":true,"categories":["porn"]}
        ],
        "safe":true,"keepHistory":true,"history":[],"bookmarks":[],"indexers":[],
        "doh":null,"dohServers":[{"id":"cloudflare","name":"Cloudflare"},{"id":"google","name":"Google"},{"id":"quad9","name":"Quad9"}]
    })
}

const SEARCH_CONFIG_ACTIONS: &[&str] = &[
    "search_settings",
    "set_search_provider",
    "set_search_options",
    "forget_search",
    "save_indexer",
    "remove_indexer",
    "set_indexer_on",
    "bookmark",
    "import_bookmarks",
];
// @personal-end

const TRANSFER_ACTIONS: &[&str] = &[
    // @personal-begin
    "search",
    "export_bookmarks",
    "download_hit",
    // @personal-end
    "add_download",
    "add_torrent_path",
    "download_preview",
    "folder_space",
    "torrent_detail",
    "confirm_torrent",
    "pause_download",
    "resume_download",
    "replace_link",
    "all_downloads",
    "bulk_downloads",
    "set_download_networks",
    "reorder_download",
    "configure_http",
    "move_download",
    "force_start",
    "set_file_priority",
    "set_torrent_limits",
    "remove_download",
    "download_path",
    "reveal_download",
    "start_held_download",
    "play_media",
];

pub fn handles_transfer_action(command: &str) -> bool {
    // @personal-begin
    SEARCH_CONFIG_ACTIONS.contains(&command) || TRANSFER_ACTIONS.contains(&command)
    // @personal-end
    // @public: TRANSFER_ACTIONS.contains(&command)
}

pub fn ack_transfer(state: &mut Value, args: &Value) {
    let transfer = &mut state["transfer"];
    if args["navigation"] == true {
        transfer["openDownloads"] = Value::Null;
    }
    if args["results"] == true {
        transfer["sourceResults"] = Value::Null;
    }
    if args["reveal"] == true {
        transfer["reveal"] = Value::Null;
    }
    if args["replace"] == true {
        transfer["replace"] = Value::Null;
    }
    // @personal-begin
    if args["indexerSave"] == true {
        transfer["indexerSave"] = Value::Null;
    }
    // @personal-end
    if let Some(id) = args["files"].as_str() {
        if let Some(queue) = transfer["autoFiles"].as_array_mut() {
            queue.retain(|entry| entry != id);
        }
    }
}

pub fn publish_transfer_result(
    state: &mut Value,
    command: &str,
    args: &Value,
    result: Result<Value, String>,
) -> bool {
    if !handles_transfer_action(command) {
        return false;
    }
    let section = string(args, "section");
    let id = &args["id"];
    let transfer = &mut state["transfer"];
    let data = match result {
        Ok(data) => data,
        Err(error) => {
            match command {
                // @personal-begin
                "search_settings" => state["search"]["settingsError"] = json!(error),
                // @personal-end
                "torrent_detail" => {
                    transfer["detail"] = json!({"id":id,"section":section,"error":error})
                }
                "add_download" => transfer["sourceResults"][string(args, "source")] = json!(false),
                "download_preview" | "folder_space" => return true,
                "reveal_download" => {
                    transfer["reveal"] = json!({"fallbackId":id,"note":error});
                    return true;
                }
                "download_path" if transfer["reveal"]["fallbackId"] == *id => {
                    transfer["reveal"] = Value::Null;
                }
                // @personal-begin
                "save_indexer" => transfer["indexerSave"] = json!(false),
                // @personal-end
                _ => {}
            }
            // @personal-begin
            // Private indexer credentials and source URLs must not surface in notifications.
            // @personal-end
            // @public: // Keep source URLs out of notifications.
            state["notice"] = json!(if matches!(
                command,
                // @personal-begin
                "save_indexer" | "download_hit" | "add_download" | "replace_link"
                // @personal-end
                // @public: "add_download" | "replace_link"
            ) && state["live"] == true
            {
                match command {
                    // @personal-begin
                    "save_indexer" => "Couldn’t check and save the Torznab indexer.".to_owned(),
                    // @personal-end
                    "replace_link" => "Couldn’t replace the download link.".to_owned(),
                    _ => "Couldn’t add this download.".to_owned(),
                }
            } else {
                error
            });
            return true;
        }
    };
    // @personal-begin
    if SEARCH_CONFIG_ACTIONS.contains(&command) {
        if command == "import_bookmarks" {
            state["search"]["settings"] = data["settings"].clone();
            state["notice"] = json!(format!(
                "Added {} bookmarks · {} already saved · {} invalid.",
                bytes(&data["added"]),
                bytes(&data["duplicates"]),
                bytes(&data["invalid"])
            ));
        } else {
            state["search"]["settings"] = data;
            state["search"]["settingsError"] = Value::Null;
            if command == "save_indexer" {
                state["transfer"]["indexerSave"] = json!(true);
                state["notice"] = json!(if state["live"] == true {
                    "Torznab indexer connected."
                } else {
                    "Indexer saved for this preview."
                });
            }
        }
        return true;
    }
    // @personal-end
    match command {
        // @personal-begin
        "search" => {
            let search = &mut state["search"];
            for key in ["hits", "asked", "errors"] {
                search[key] = data[key].clone();
            }
            search["searched"] = json!(true);
            search["busy"] = json!(false);
        }
        "download_hit" | "add_download" | "add_torrent_path" => {
        // @personal-end
        // @public: "add_download" | "add_torrent_path" => {
            if command == "add_download" {
                transfer["sourceResults"][string(args, "source")] = json!(true);
            }
            // @personal-begin
            if args["chooseFiles"] == true || command == "download_hit" {
            // @personal-end
            // @public: if args["chooseFiles"] == true {
                if let Some(id) = data["id"].as_str() {
                    let mut queue = array(transfer, "autoFiles").to_vec();
                    if !queue.iter().any(|entry| entry == id) {
                        queue.push(json!(id));
                    }
                    transfer["autoFiles"] = json!(queue);
                }
            }
            // @personal-begin
            if command == "download_hit" {
                transfer["openDownloads"] = json!(true);
            }
            // @personal-end
            state["notice"] = json!("Added to Downloads.");
        }
        "download_preview" => transfer["preview"] = json!({"args":args,"data":data}),
        "folder_space" => transfer["space"] = json!({"dir":args["dir"],"free":data}),
        "torrent_detail" => transfer["detail"] = json!({"id":id,"section":section,"data":data}),
        "replace_link" => {
            transfer["replace"] = json!({"id":id,"data":data});
            if data["match"] == true {
                state["notice"] = json!(if data["kept"] == true {
                    "Continuing with the new link."
                } else {
                    "Starting over with the new link."
                });
            }
        }
        "download_path" => {
            transfer["reveal"] = if transfer["reveal"]["fallbackId"] == *id {
                json!({"path":data["path"],"note":transfer["reveal"]["note"]})
            } else {
                data
            };
        }
        "all_downloads" | "bulk_downloads" => {
            let failed = array(&data, "failed").len();
            state["notice"] = json!(if failed > 0 {
                format!(
                    "Updated {} downloads. {failed} could not be changed.",
                    bytes(&data["done"])
                )
            } else {
                format!("Updated {} downloads.", bytes(&data["done"]))
            });
        }
        // @personal-begin
        "export_bookmarks" => {
            if let Some(path) = args["path"].as_str() {
                let written = serde_json::to_vec_pretty(&data)
                    .ok()
                    .and_then(|contents| std::fs::write(path, contents).ok())
                    .is_some();
                state["notice"] = json!(if written {
                    "Bookmarks exported."
                } else {
                    "Couldn’t save the bookmarks file."
                });
            }
        }
        // @personal-end
        "confirm_torrent" => {
            state["notice"] = json!(if args["start"] == true {
                "Torrent queued for download."
            } else {
                "Torrent added, paused."
            })
        }
        "set_download_networks" => state["notice"] = json!("Download networks saved."),
        "pause_download" => state["notice"] = json!("Download paused."),
        "resume_download" => state["notice"] = json!("Download resumed."),
        "force_start" => state["notice"] = json!("Download started."),
        "configure_http" | "set_torrent_limits" => {
            state["notice"] = json!("Download options saved.")
        }
        "move_download" => state["notice"] = json!("Download moved."),
        "remove_download" => state["notice"] = json!("Download removed."),
        "start_held_download" => state["notice"] = json!("Destination set. Download queued."),
        "play_media" if state["live"] != true => {
            state["notice"] = json!("The preview does not launch a media player.")
        }
        _ => {}
    }
    true
}

impl Demo {
    fn tick_downloads(&mut self, now: u64) {
        let settings = &self.state["settings"];
        let budget = if settings["slowMode"] == true {
            bytes(&settings["slowLimit"])
        } else {
            u64::MAX
        };
        let slots_http = bytes(&settings["maxActiveHttp"]);
        let slots_torrent = bytes(&settings["maxActiveTorrents"]);
        let global_seed_ratio = settings["seedRatio"].as_f64();
        let (weekday, minute) = preview_local_time(now);
        let schedule_open = schedule_open_at(&settings["schedule"], weekday, minute);
        let display_links = array(&self.state, "links");
        let links: Vec<_> = self
            .fixture_link_ids
            .iter()
            .filter_map(|id| {
                let link = display_links
                    .iter()
                    .find(|link| link["id"] == id.as_str())?;
                Some((
                    id.clone(),
                    bytes(&link["down"]),
                    link["budget"]["blocked"] == true,
                ))
            })
            .collect();
        let jobs = self.state["downloads"]
            .as_array_mut()
            .expect("demo downloads");
        let mut running = [0_u64; 2];
        for d in jobs.iter().filter(|d| d["status"] == "running") {
            running[usize::from(d["kind"] == "torrent")] += 1;
        }
        let limits = [slots_http, slots_torrent];
        let mut queue = 0;
        // Existing array order is the queue's order. Display order is computed by the view.
        for job in jobs {
            let torrent = job["kind"] == "torrent";
            let job_type = usize::from(torrent);
            let status = string(job, "status").to_owned();
            let eligible = links.iter().filter(|(id, _, _)| {
                array(job, "networks").is_empty()
                    || array(job, "networks").iter().any(|n| n == id.as_str())
            });
            let available: Vec<_> = eligible
                .clone()
                .filter(|(_, down, _)| *down > 0)
                .map(|(id, down, _)| (id.clone(), *down))
                .collect();
            if job["status"] == "seeding" {
                let ratio = job["ratio_limit"].as_f64().or(global_seed_ratio);
                let limit = bytes(&job["up_limit"]);
                let wait = if available.is_empty() {
                    let capped = eligible.clone().any(|(_, _, capped)| *capped);
                    json!(if capped { "quota" } else { "network" })
                } else {
                    Value::Null
                };
                job["wait"] = wait;
                let rate = if available.is_empty() {
                    0
                } else if limit == 0 {
                    210 * 1024
                } else {
                    (210 * 1024).min(limit)
                };
                let uploaded = bytes(&job["uploaded"]).saturating_add(rate);
                let current = uploaded as f64 / bytes(&job["total"]).max(1) as f64;
                job["ratio"] = json!(current);
                job["uploaded"] = json!(uploaded);
                job["up_rate"] = json!(rate);
                if ratio.is_some_and(|limit| limit >= 0.0 && current >= limit) {
                    job["ratio_reached"] = json!(true);
                    job["status"] = json!("done");
                    job["up_rate"] = json!(0);
                }
                continue;
            }
            if !job["hold"].is_null() || !matches!(status.as_str(), "running" | "queued") {
                continue;
            }
            if !schedule_open && job["ignoreSchedule"] != true {
                job["wait"] = json!("schedule");
                job["status"] = json!("queued");
                job["queue_pos"] = Value::Null;
                job["rate"] = json!(0);
                job["eta_sec"] = Value::Null;
                continue;
            }
            if available.is_empty() {
                let capped = eligible.into_iter().any(|(_, _, capped)| *capped);
                job["wait"] = json!(if capped { "quota" } else { "network" });
                job["status"] = json!("queued");
                job["queue_pos"] = Value::Null;
                job["rate"] = json!(0);
                job["eta_sec"] = Value::Null;
                continue;
            }
            if status == "queued" {
                if limits[job_type] > 0 && running[job_type] >= limits[job_type] {
                    queue += 1;
                    job["wait"] = Value::Null;
                    job["queue_pos"] = json!(queue);
                    continue;
                }
                job["status"] = json!("running");
                running[job_type] += 1;
            }
            let rate = available.iter().map(|(_, n)| n).sum::<u64>() * 2 / 3;
            let specific = bytes(&job["down_limit"]);
            let total = bytes(&job["total"]);
            let done = bytes(&job["done"]);
            let rate = (rate.min(budget) / running[job_type].max(1)).min(if specific > 0 {
                specific
            } else {
                u64::MAX
            });
            let amount = total.saturating_sub(done).min(rate);
            job["wait"] = Value::Null;
            job["queue_pos"] = Value::Null;
            job["done"] = json!(done + amount);
            job["rate"] = json!(amount);
            job["eta_sec"] = total
                .saturating_sub(done + amount)
                .checked_div(amount)
                .map_or(Value::Null, |n| json!(n));
            for (i, (id, rate)) in available.iter().enumerate() {
                if job["ranges"] == false && !torrent && i > 0 {
                    continue;
                }
                let share = if job["ranges"] == false && !torrent {
                    amount
                } else {
                    (amount as u128 * *rate as u128
                        / available.iter().map(|(_, n)| *n as u128).sum::<u128>())
                        as u64
                };
                job["per_link"][id] = json!(bytes(&job["per_link"][id]).saturating_add(share));
            }
            if total > 0 && done + amount >= total {
                job["status"] = json!(if torrent
                    && job["ratio_limit"] != 0
                    && global_seed_ratio != Some(0.0)
                {
                    "seeding"
                } else {
                    "done"
                });
                job["rate"] = json!(0);
                job["eta_sec"] = Value::Null;
            }
        }
    }

    fn transfer_call(&mut self, command: &str, args: &Value) -> Option<Result<Value, String>> {
        if !handles_transfer_action(command) {
            return None;
        }
        // @personal-begin
        let result = if SEARCH_CONFIG_ACTIONS.contains(&command)
            || matches!(command, "search" | "export_bookmarks")
        {
            self.search_call(command, args)
        } else {
            self.download_call(command, args)
        };
        // @personal-end
        // @public: let result = self.download_call(command, args);
        Some(result)
    }

    // @personal-begin
    fn search_call(&mut self, command: &str, args: &Value) -> Result<Value, String> {
        let cfg = &mut self.state["search"]["settings"];
        let id = string(args, "id");
        match command {
            "search_settings" => {}
            "search" => {
                let query = string(args, "query").trim();
                let category = string(args, "category");
                if query.is_empty() {
                    return Err("Enter words to find torrents.".to_owned());
                }
                let asked: Vec<_> = array(cfg, "providers")
                    .iter()
                    .filter(|p| p["on"] == true && (cfg["safe"] == false || p["nsfw"] != true))
                    .chain(array(cfg, "indexers").iter().filter(|p| p["on"] == true))
                    .map(|p| p["id"].clone())
                    .collect();
                if asked.is_empty() {
                    return Err("Turn on a search site first.".to_owned());
                }
                let mut hits = Vec::new();
                if asked.contains(&json!("preview")) {
                    let lower = query.to_lowercase();
                    for (i, item) in CATALOG.iter().enumerate() {
                        if (matches!(category, "" | "all") || category == item.1)
                            && lower
                                .split_whitespace()
                                .all(|word| item.0.to_lowercase().contains(word))
                        {
                            hits.push(catalog_hit(i));
                        }
                    }
                }
                if matches!(category, "" | "all" | "apps")
                    && query.to_lowercase().contains("private")
                {
                    for indexer in array(cfg, "indexers").iter().filter(|ix| ix["on"] == true) {
                        hits.push(json!({
                            "provider":indexer["name"],"providerId":indexer["id"],"name":"Private library sample",
                            "magnet":"","magnetPage":"https://indexer.example.invalid/preview.torrent","magnetPageKey":"apikey",
                            "size":96*MIB,"seeders":4,"peers":2,"category":"apps","infoHash":"","details":null
                        }));
                    }
                }
                if cfg["keepHistory"] == true {
                    let history = cfg["history"].as_array_mut().expect("search history");
                    history.retain(|h| !string_eq_ignore_case(h, query));
                    history.insert(0, json!(query));
                    history.truncate(50);
                }
                return Ok(json!({"hits":hits,"errors":[],"asked":asked}));
            }
            "set_search_provider" | "set_indexer_on" => {
                let key = if command == "set_search_provider" {
                    "providers"
                } else {
                    "indexers"
                };
                let row = by_id(&mut cfg[key], id).ok_or("Search source not found.")?;
                row["on"] = json!(args["on"] == true);
            }
            "set_search_options" => {
                if let Some(safe) = args["safe"].as_bool() {
                    cfg["safe"] = json!(safe);
                }
                if let Some(history) = args["keepHistory"].as_bool() {
                    cfg["keepHistory"] = json!(history);
                    if !history {
                        cfg["history"] = json!([]);
                    }
                }
                if let Some(doh) = args["doh"].as_str() {
                    cfg["doh"] = if doh == "off" {
                        Value::Null
                    } else {
                        json!(doh)
                    };
                }
            }
            "forget_search" => {
                let history = cfg["history"].as_array_mut().expect("search history");
                if let Some(query) = args["query"].as_str() {
                    history.retain(|entry| entry != query);
                } else {
                    history.clear();
                }
            }
            "save_indexer" => {
                let name = string(args, "name").trim();
                let raw_url = string(args, "url")
                    .split(['?', '#'])
                    .next()
                    .unwrap_or_default();
                let url = sanitized_url(raw_url);
                let Some(url) = url else {
                    return Err("Enter a Torznab HTTP or HTTPS address.".to_owned());
                };
                if name.is_empty() {
                    return Err("Enter an indexer name.".to_owned());
                }
                let key = string(args, "apiKey").trim();
                if id.is_empty() && key.is_empty() {
                    return Err("Enter the API key.".to_owned());
                }
                if !key.is_empty() && url.contains(key) {
                    return Err("Put the API key in its own field.".to_owned());
                }
                let on = array(cfg, "indexers")
                    .iter()
                    .find(|row| row["id"] == id)
                    .is_none_or(|row| row["on"] == true);
                let id = if id.is_empty() {
                    let next = self.next_id;
                    self.next_id += 1;
                    format!("preview-indexer-{next}")
                } else {
                    id.to_owned()
                };
                let authority = url
                    .split_once("://")
                    .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
                    .unwrap_or_default();
                let local = ["localhost", "127.", "[::1]", "192.168.", "10."]
                    .iter()
                    .any(|prefix| authority.starts_with(prefix));
                let next = json!({"id":id,"name":name,"url":url,"on":on,"categories":["all"],"local":local});
                let indexers = cfg["indexers"].as_array_mut().expect("search indexers");
                if let Some(row) = indexers.iter_mut().find(|row| row["id"] == id) {
                    *row = next;
                } else {
                    indexers.push(next);
                }
            }
            "remove_indexer" => cfg["indexers"]
                .as_array_mut()
                .expect("search indexers")
                .retain(|row| row["id"] != id),
            "bookmark" => {
                let hit =
                    clean_bookmark(&args["hit"]).ok_or("Choose a torrent result to bookmark.")?;
                let bookmarks = cfg["bookmarks"].as_array_mut().expect("search bookmarks");
                bookmarks.retain(|entry| hit_key(entry) != hit_key(&hit));
                if args["on"] == true {
                    bookmarks.insert(0, hit);
                }
            }
            "export_bookmarks" => {
                return Ok(
                    json!({"app":"TwinTunnel","kind":"search-bookmarks","version":1,"bookmarks":cfg["bookmarks"]}),
                )
            }
            "import_bookmarks" => {
                let data: Value = serde_json::from_str(string(args, "data"))
                    .map_err(|_| "That file isn’t a bookmarks export.")?;
                let list = data
                    .get("bookmarks")
                    .unwrap_or(&data)
                    .as_array()
                    .ok_or("That file has no bookmarks.")?;
                let mut added = 0;
                let mut duplicates = 0;
                let mut invalid = 0;
                let saved = cfg["bookmarks"].as_array_mut().expect("search bookmarks");
                for item in list {
                    match clean_bookmark(item) {
                        Some(hit) if saved.iter().any(|row| hit_key(row) == hit_key(&hit)) => {
                            duplicates += 1
                        }
                        Some(hit) => {
                            saved.push(hit);
                            added += 1;
                        }
                        None => invalid += 1,
                    }
                }
                return Ok(
                    json!({"added":added,"duplicates":duplicates,"invalid":invalid,"settings":cfg}),
                );
            }
            _ => unreachable!("recognized search command"),
        }
        Ok(cfg.clone())
    }
    // @personal-end
}

fn schedule_open_at(window: &Value, weekday: usize, minute: u64) -> bool {
    if window["enabled"] != true {
        return true;
    }
    let start = bytes(&window["start"]).min(1439);
    let end = bytes(&window["end"]).min(1439);
    let today = window["days"][weekday] == true;
    let yesterday = window["days"][(weekday + 6) % 7] == true;
    match start.cmp(&end) {
        std::cmp::Ordering::Equal => today,
        std::cmp::Ordering::Less => today && (start..end).contains(&minute),
        std::cmp::Ordering::Greater => today && minute >= start || yesterday && minute < end,
    }
}

#[cfg(windows)]
fn preview_local_time(_now: u64) -> (usize, u64) {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
    let mut local = SYSTEMTIME::default();
    // GetLocalTime writes to the caller's SYSTEMTIME and keeps no reference to it.
    unsafe {
        GetLocalTime(&mut local);
    }
    (
        (usize::from(local.wDayOfWeek) + 6) % 7,
        u64::from(local.wHour) * 60 + u64::from(local.wMinute),
    )
}

#[cfg(not(windows))]
fn preview_local_time(now: u64) -> (usize, u64) {
    let days = now / 86_400_000;
    (((days + 3) % 7) as usize, now / 60_000 % 1440)
}

// @personal-begin
fn string_eq_ignore_case(value: &Value, text: &str) -> bool {
    value
        .as_str()
        .is_some_and(|value| value.to_lowercase() == text.to_lowercase())
}

fn sanitized_url(value: &str) -> Option<String> {
    let value = value.trim();
    if !http_url(value) {
        return None;
    }
    let (scheme, rest) = value.split_once("://")?;
    let split = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest[..split].rsplit('@').next().filter(|s| !s.is_empty())?;
    let (path, query) = rest[split..]
        .split('#')
        .next()?
        .split_once('?')
        .unwrap_or((&rest[split..], ""));
    let query: Vec<_> = query
        .split('&')
        .filter(|s| !s.is_empty())
        .filter(|s| {
            let key = s.split('=').next().unwrap_or_default().to_ascii_lowercase();
            !matches!(
                key.as_str(),
                "apikey" | "api_key" | "jackett_apikey" | "token" | "passkey"
            )
        })
        .collect();
    let path = path.split('#').next().unwrap_or_default();
    Some(format!(
        "{scheme}://{authority}{path}{}",
        if query.is_empty() {
            String::new()
        } else {
            format!("?{}", query.join("&"))
        }
    ))
}

fn clean_bookmark(hit: &Value) -> Option<Value> {
    if string(hit, "name").trim().is_empty() {
        return None;
    }
    let magnet = string(hit, "magnet");
    let safe_params: Vec<_> = magnet
        .strip_prefix("magnet:?")
        .unwrap_or_default()
        .split('&')
        .filter(|value| {
            value.starts_with("xt=urn:btih:")
                || value.starts_with("xt=urn:btmh:")
                || value.starts_with("dn=")
        })
        .collect();
    let magnet = if safe_params.iter().any(|value| value.starts_with("xt=")) {
        format!("magnet:?{}", safe_params.join("&"))
    } else {
        String::new()
    };
    let page = sanitized_url(string(hit, "magnetPage"));
    if magnet.is_empty() && page.is_none() {
        return None;
    }
    let mut result =
        json!({"magnet":magnet,"magnetPage":page,"details":sanitized_url(string(hit, "details"))});
    for key in [
        "provider",
        "providerId",
        "name",
        "infoHash",
        "size",
        "seeders",
        "peers",
        "uploaded",
        "category",
        "magnetPageKey",
        "warning",
    ] {
        if let Some(value) = hit.get(key).filter(|v| !v.is_array() && !v.is_object()) {
            result[key] = value.clone();
        }
    }
    Some(result)
}
// @personal-end
impl Demo {
    fn download_call(&mut self, command: &str, args: &Value) -> Result<Value, String> {
        let id = string(args, "id");
        match command {
            "reveal_download" => {
                return Err("File Explorer isn’t opened in the preview.".to_owned())
            }
            // @personal-begin
            "download_hit" | "add_download" | "add_torrent_path" => {
            // @personal-end
            // @public: "add_download" | "add_torrent_path" => {
                return self.add_transfer(command, args)
            }
            "folder_space" => return Ok(json!(180 * (1_u64 << 30))),
            "download_preview" => {
                let source = string(args, "source");
                if !http_url(source) {
                    return Err("Enter an HTTP or HTTPS download link.".to_owned());
                }
                let duplicate = array(&self.state, "downloads")
                    .iter()
                    .any(|d| d["source"] == source);
                let routes: Vec<_> = array(&self.state, "links")
                    .iter()
                    .filter(|l| {
                        l["usable"] == true
                            && (array(args, "networks").is_empty()
                                || array(args, "networks").iter().any(|n| *n == l["id"]))
                    })
                    .map(|l| l["id"].clone())
                    .collect();
                return Ok(
                    json!({"name":transfer_filename(source),"size":512 * MIB,"ranges":true,"routes":routes,"duplicate":duplicate}),
                );
            }
            "set_download_networks" => return self.set_download_networks(args),
            "all_downloads" | "bulk_downloads" => return self.many_downloads(command, args),
            _ => {}
        }
        let downloads = self.state["downloads"]
            .as_array_mut()
            .expect("demo downloads");
        let index = downloads
            .iter()
            .position(|d| d["id"] == id)
            .ok_or("Download not found.")?;
        if command == "reorder_download" {
            let target = string(args, "target");
            let valid = |d: &Value| d["status"] == "queued" && d["wait"].is_null();
            let to = downloads
                .iter()
                .position(|d| d["id"] == target && valid(d))
                .ok_or("Both downloads must be waiting for a slot.")?;
            if !valid(&downloads[index]) {
                return Err("Both downloads must be waiting for a slot.".to_owned());
            }
            let row = downloads.remove(index);
            downloads.insert(to, row);
            for (i, row) in downloads.iter_mut().filter(|row| valid(row)).enumerate() {
                row["queue_pos"] = json!(i + 1);
            }
            return Ok(json!({"ok":true}));
        }
        if command == "remove_download" {
            downloads.remove(index);
            return Ok(json!({"ok":true}));
        }
        let item = &mut downloads[index];
        let is_torrent = item["kind"] == "torrent";
        let status = string(item, "status").to_owned();
        match command {
            "pause_download" => change_download_status(item, "pause")?,
            "resume_download" => change_download_status(item, "resume")?,
            "force_start" => {
                if item["hold"].is_null() && status == "queued" {
                    item["status"] = json!("running");
                    item["wait"] = Value::Null;
                    item["ignoreSchedule"] = json!(true);
                }
            }
            "start_held_download" => {
                let folder = string(args, "dir");
                if folder.trim().is_empty() || item["hold"] != "folder" {
                    return Err("Choose a folder for this download.".to_owned());
                }
                item["dir"] = json!(folder);
                item["hold"] = Value::Null;
                item["status"] = json!("queued");
            }
            "replace_link" => {
                let url = string(args, "url");
                if is_torrent || !http_url(url) {
                    return Err("Enter a valid HTTP or HTTPS link.".to_owned());
                }
                let restart = args["restart"] == true;
                let sha = string(args, "sha256");
                let same_file = item["source"] == url || !sha.is_empty() && item["sha256"] == sha;
                if !restart && !same_file {
                    return Ok(
                        json!({"match":false,"reason":"The replacement could not be verified as the same file."}),
                    );
                }
                if restart {
                    item["done"] = json!(0);
                    item["per_link"] = json!({});
                }
                item["source"] = json!(url);
                item["sha256"] = args["sha256"].clone();
                item["checksum_failed"] = json!(false);
                item["needs_link"] = json!(false);
                item["error"] = Value::Null;
                item["status"] = json!("queued");
                item["wait"] = Value::Null;
                return Ok(json!({"match":true,"kept":!restart}));
            }
            "configure_http" => {
                if is_torrent {
                    return Err(
                        "Link download options are only available for HTTP files.".to_owned()
                    );
                }
                if args["networks"].is_array() {
                    if status == "running" && item["ranges"] != true {
                        return Err("Pause this download before changing its networks.".to_owned());
                    }
                    item["networks"] = args["networks"].clone();
                }
                if args["limit"].is_u64() {
                    item["down_limit"] = args["limit"].clone();
                }
            }
            "move_download" => {
                let folder = string(args, "dir");
                if is_torrent
                    || !matches!(status.as_str(), "paused" | "done" | "failed")
                    || folder.trim().is_empty()
                {
                    return Err(
                        "Pause this link download and choose a destination folder.".to_owned()
                    );
                }
                item["dir"] = json!(folder);
            }
            "torrent_detail" => {
                if !is_torrent {
                    return Err("This download is not a torrent.".to_owned());
                }
                return Ok(torrent_detail_demo(item, string(args, "section")));
            }
            "confirm_torrent" => {
                if !is_torrent || item["hold"] != "files" {
                    return Err("This torrent is no longer waiting for file selection.".to_owned());
                }
                let priorities = array(args, "priorities");
                if !priorities.iter().any(|p| bytes(p) > 0)
                    || priorities.len() != array(item, "files").len()
                {
                    return Err("Select at least one file.".to_owned());
                }
                let files = item["files"].as_array_mut().expect("torrent files");
                for (file, priority) in files.iter_mut().zip(priorities) {
                    file["priority"] = json!(bytes(priority).min(3));
                }
                item["total"] = json!(files
                    .iter()
                    .filter(|f| bytes(&f["priority"]) > 0)
                    .map(|f| bytes(&f["size"]))
                    .sum::<u64>());
                item["hold"] = Value::Null;
                item["status"] = json!(if args["start"] == true {
                    "queued"
                } else {
                    "paused"
                });
            }
            "set_file_priority" => {
                if !is_torrent {
                    return Err("This download does not have torrent files.".to_owned());
                }
                let mut files = demo_files(item);
                for index in array(args, "files").iter().filter_map(Value::as_u64) {
                    if let Some(file) = files.iter_mut().find(|f| f["index"] == index) {
                        file["priority"] = json!(bytes(&args["priority"]).min(3));
                    }
                }
                item["files"] = json!(files);
            }
            "set_torrent_limits" => {
                if !is_torrent {
                    return Err("Only torrents have sharing limits.".to_owned());
                }
                for (key, setting) in [
                    ("down_limit", "down"),
                    ("up_limit", "up"),
                    ("ratio_limit", "ratio"),
                ] {
                    item[key] = args[setting].clone();
                }
                item["ratio_reached"] = json!(false);
            }
            "download_path" => {
                let path = std::path::Path::new(string(item, "dir")).join(string(item, "name"));
                return Ok(json!({"path":path}));
            }
            "play_media" => {}
            _ => unreachable!("recognized download command"),
        }
        Ok(json!({"ok":true}))
    }

    fn add_transfer(&mut self, command: &str, args: &Value) -> Result<Value, String> {
        // @personal-begin
        let hit = command == "download_hit";
        // @personal-end
        let source = string(
            args,
            match command {
                // @personal-begin
                "download_hit" => "magnet",
                // @personal-end
                "add_torrent_path" => "path",
                _ => "source",
            },
        );
        // @personal-begin
        let cfg = &self.state["search"]["settings"];
        let candidate = if hit {
            array(&self.state["search"], "hits")
                .iter()
                .chain(array(cfg, "bookmarks"))
                .find(|h| {
                    !source.is_empty() && h["magnet"] == source
                        || args["page"]
                            .as_str()
                            .is_some_and(|url| h["magnetPage"] == url)
                })
                .cloned()
        } else {
            None
        };
        if candidate
            .as_ref()
            .is_some_and(|h| cfg["safe"] == true && !safe_hit(h, cfg))
        {
            return Err("Safe mode hides this result.".to_owned());
        }
        let source = if source.is_empty() && hit {
            string(args, "page")
        } else {
            source
        };
        let torrent = hit || torrent_source(source);
        // @personal-end
        // @public: let torrent = torrent_source(source);
        let checksum = if command == "add_download" && !args["sha256"].is_null() {
            let checksum = args["sha256"]
                .as_str()
                .map(str::trim)
                .filter(|value| {
                    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
                .ok_or("A SHA-256 is 64 hexadecimal characters")?;
            if torrent {
                return Err("SHA-256 verification requires an HTTP or HTTPS download".into());
            }
            Some(checksum.to_ascii_lowercase())
        } else {
            None
        };
        // @personal-begin
        let path = torrent && !hit && !source.starts_with("magnet:");
        // @personal-end
        // @public: let path = torrent && !source.starts_with("magnet:");
        let default = self.state["settings"]["downloadDir"]
            .as_str()
            .unwrap_or(DEFAULT_FOLDER);
        let dir = args["dir"].as_str().filter(|s| !s.trim().is_empty());
        if dir.is_none() && self.state["settings"]["askDownloadFolder"] == true {
            return Err("Choose where to save this download.".to_owned());
        }
        if source.is_empty() || !torrent && !http_url(source) {
            return Err("Enter an HTTP link, a magnet, or a .torrent file.".to_owned());
        }
        if source.starts_with("magnet:")
            && !source.starts_with("magnet:?xt=urn:btih:")
            && !source.contains("&xt=urn:btih:")
            && !source.contains("?xt=urn:btmh:")
        {
            return Err("The magnet is missing a supported torrent hash.".to_owned());
        }
        let already = array(&self.state, "downloads")
            .iter()
            .any(|d| d["source"] == source);
        if already {
            return Err("This download is already in Downloads.".to_owned());
        }
        let networks = array(args, "networks");
        validate_download_networks(&self.state, networks)?;
        let mut name = args["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned)
            // @personal-begin
            .or_else(|| {
                candidate
                    .as_ref()
                    .and_then(|hit| hit["name"].as_str())
                    .map(str::to_owned)
            })
            // @personal-end
            .unwrap_or_else(|| transfer_filename(source));
        // @personal-begin
        let mut size = candidate
            .as_ref()
            .and_then(|h| h["size"].as_u64())
            .unwrap_or(512 * MIB);
        // @personal-end
        // @public: let mut size = 512 * MIB;
        let mut files = Vec::new();
        if path {
            let metadata = parse_preview_torrent(source)?;
            name = metadata.0;
            files = metadata.1;
            size = files.iter().fold(0_u64, |size, file| {
                size.saturating_add(bytes(&file["size"]))
            });
        } else if torrent {
            // @personal-begin
            if !source.starts_with("magnet:") && !hit {
            // @personal-end
            // @public: if !source.starts_with("magnet:") {
                return Err("Choose a valid torrent source.".to_owned());
            }
            if name == "Torrent" {
                if let Some(display) = source
                    .split(['?', '&'])
                    .find_map(|arg| arg.strip_prefix("dn="))
                {
                    let display = simple_percent_decode(display);
                    if !display.is_empty() {
                        name = display;
                    }
                }
            }
            files
                .push(json!({"index":0,"name":name,"path":name,"size":size,"done":0,"priority":1}));
        }
        let dir = dir.unwrap_or(default);
        let id = format!("demo-{}", self.next_id);
        self.next_id += 1;
        // @personal-begin
        let choosing = torrent && (args["chooseFiles"] == true || hit);
        // @personal-end
        // @public: let choosing = torrent && args["chooseFiles"] == true;
        let status = if choosing || args["paused"] == true {
            "paused"
        } else {
            "queued"
        };
        let mut row = demo_download(&id, &name, source, dir, unix_ms(), status, (0, size));
        row["kind"] = json!(if torrent { "torrent" } else { "http" });
        row["ranges"] = json!(!torrent);
        row["networks"] = json!(networks);
        if torrent {
            row["files"] = json!(files);
            if choosing {
                row["hold"] = json!("files");
            }
        } else {
            row["sha256"] = json!(checksum);
        }
        let downloads = self.state["downloads"]
            .as_array_mut()
            .expect("demo downloads");
        downloads.push(row);
        self.event("Download added to the preview queue.");
        Ok(json!({"id":id}))
    }

    fn set_download_networks(&mut self, args: &Value) -> Result<Value, String> {
        let ids = args["ids"]
            .as_array()
            .filter(|ids| !ids.is_empty())
            .ok_or("Select one or more downloads.")?;
        let networks = args["networks"]
            .as_array()
            .ok_or("Choose which networks to use.")?;
        validate_download_networks(&self.state, networks)?;
        let downloads = self.state["downloads"]
            .as_array_mut()
            .expect("demo downloads");
        let positions = ids
            .iter()
            .map(|id| {
                downloads
                    .iter()
                    .position(|item| item["id"] == *id)
                    .ok_or("Download not found.")
            })
            .collect::<Result<Vec<_>, _>>()?;
        if positions
            .iter()
            .any(|index| !can_set_download_networks(&downloads[*index]))
        {
            return Err(
                "Pause running, queued, or seeding downloads before changing their networks."
                    .to_owned(),
            );
        }
        let mut allowed = Vec::new();
        for network in networks {
            if !allowed.contains(&network) {
                allowed.push(network);
            }
        }
        for index in positions {
            downloads[index]["networks"] = json!(allowed);
        }
        Ok(json!({"ok":true}))
    }

    fn many_downloads(&mut self, command: &str, args: &Value) -> Result<Value, String> {
        let op = string(args, "action");
        let downloads = self.state["downloads"]
            .as_array_mut()
            .expect("demo downloads");
        let ids: Vec<_> = if command == "bulk_downloads" {
            array(args, "ids")
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        } else {
            downloads
                .iter()
                .filter(|d| match op {
                    "pause" => matches!(string(d, "status"), "running" | "queued" | "seeding"),
                    "resume" => {
                        d["hold"].is_null() && (d["status"] == "paused" || d["hushed"] == true)
                    }
                    "clear" => d["hold"].is_null() && d["status"] == "done",
                    _ => false,
                })
                .map(|d| string(d, "id").to_owned())
                .collect()
        };
        let mut done = 0;
        let mut failed = Vec::new();
        for id in ids {
            let Some(index) = downloads.iter().position(|d| d["id"] == id) else {
                continue;
            };
            let row = &mut downloads[index];
            let result = match op {
                "pause" | "resume" => {
                    if op == "pause" && command == "all_downloads" && row["status"] == "seeding" {
                        row["hushed"] = json!(true);
                    }
                    if op == "resume" {
                        row["hushed"] = Value::Null;
                    }
                    change_download_status(row, op)
                }
                "remove" | "clear" => {
                    downloads.remove(index);
                    Ok(())
                }
                _ => return Err("Unknown bulk download action.".to_owned()),
            };
            match result {
                Ok(()) => done += 1,
                Err(error) => failed.push(json!({"id":id,"error":error})),
            }
        }
        Ok(json!({"done":done,"failed":failed}))
    }
}

fn change_download_status(row: &mut Value, action: &str) -> Result<(), String> {
    if !row["hold"].is_null() {
        return Err("Finish choosing the download’s files or folder first.".to_owned());
    }
    let torrent = row["kind"] == "torrent";
    let status = string(row, "status");
    let updated = match (action, status) {
        ("pause", "running" | "queued") => "paused",
        ("pause", "seeding") => "done",
        ("resume", "paused" | "failed")
            if row["checksum_failed"] != true && row["needs_link"] != true =>
        {
            if row["ranges"] != true && !torrent {
                row["done"] = json!(0);
                row["per_link"] = json!({});
            }
            row["error"] = Value::Null;
            "queued"
        }
        ("resume", "queued") if row["wait"] == "retry" => "queued",
        ("resume", "done") if torrent && row["ratio_reached"] != true => "seeding",
        _ => return Err("This action is unavailable for that download.".to_owned()),
    };
    row["status"] = json!(updated);
    row["rate"] = json!(0);
    row["up_rate"] = json!(0);
    row["wait"] = Value::Null;
    row["eta_sec"] = Value::Null;
    row["queue_pos"] = Value::Null;
    row["ignoreSchedule"] = Value::Null;
    Ok(())
}

fn transfer_filename(source: &str) -> String {
    if source.starts_with("magnet:") {
        return "Torrent".to_owned();
    }
    let path = source.split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = simple_percent_decode(name);
    if name.trim().is_empty() {
        "Download".to_owned()
    } else {
        name
    }
}

fn simple_percent_decode(value: &str) -> String {
    let mut out = Vec::with_capacity(value.len());
    let mut i = 0;
    let bytes = value.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(decoded) = u8::from_str_radix(hex, 16) {
                    out.push(decoded);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out)
        .chars()
        .filter(|c| !c.is_control())
        .take(420)
        .collect()
}

fn demo_files(item: &Value) -> Vec<Value> {
    if let Some(files) = item["files"].as_array() {
        let mut files = files.clone();
        let mut done = bytes(&item["done"]);
        for file in &mut files {
            if bytes(&file["priority"]) == 0 {
                continue;
            }
            let written = bytes(&file["size"]).min(done);
            file["done"] = json!(written);
            done -= written;
        }
        return files;
    }
    vec![
        json!({"index":0,"name":item["name"],"path":item["name"],"size":item["total"],"done":item["done"],"priority":1}),
    ]
}

fn torrent_detail_demo(item: &Value, section: &str) -> Value {
    let hash = string(item, "source")
        .split("urn:btih:")
        .nth(1)
        .and_then(|s| s.split('&').next())
        .unwrap_or_default();
    let count = bytes(&item["peers"]).min(64) as usize;
    let countries: [&str; 12] = [
        "US", "GB", "DE", "FR", "IN", "JP", "BR", "AU", "CA", "SE", "ZA", "ES",
    ];
    let total_weight = (count * (count + 1) / 2).max(1) as u128;
    let weighted = |key: &str, weight: usize| {
        (u128::from(bytes(&item[key])) * weight as u128 / total_weight) as u64
    };
    let include = |name| {
        section.is_empty()
            || section == name
            || section == "overview" && matches!(name, "peers" | "pieces")
    };
    let pieces = include("pieces").then(|| {
        let fraction = bytes(&item["done"]) as f64 / bytes(&item["total"]).max(1) as f64;
        (0..120)
            .map(|i| (fraction * 120.0 - f64::from(i)).clamp(0.0, 1.0))
            .collect::<Vec<_>>()
    });
    let peers: Vec<_> = if include("peers") {
        (0..count)
            .map(|i| {
                json!({
                    "addr": format!("192.0.2.{}:6881", i + 1),
                    "client": "Preview peer",
                    "via": LINKS[i % LINKS.len()],
                    "demoCountry": countries[i % countries.len()],
                    "down": weighted("rate", count - i),
                    "up": weighted("up_rate", i + 1),
                    "downloaded": weighted("done", count - i),
                    "uploaded": weighted("uploaded", i + 1),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let files = if include("files") {
        demo_files(item)
    } else {
        Vec::new()
    };
    let trackers = if include("trackers") {
        vec![json!({"url":"https://tracker.example.invalid/announce","status":"Preview"})]
    } else {
        Vec::new()
    };
    json!({
        "name": item["name"], "savePath": item["dir"], "infoHash": hash, "files": files,
        "freeSpace": 180 * (1_u64 << 30), "pieces": pieces,
        "pieceCount": if include("pieces") { 120 } else { 0 }, "pieceSize": 4*MIB,
        "peers": peers, "trackers": trackers
    })
}

enum Benc<'a> {
    Integer(u64),
    Bytes(&'a [u8]),
    List(Vec<Benc<'a>>),
    Dict(Vec<(&'a [u8], Benc<'a>)>),
}

impl<'a> Benc<'a> {
    fn get(&self, key: &[u8]) -> Option<&Self> {
        match self {
            Self::Dict(fields) => fields
                .iter()
                .find(|(tag, _)| *tag == key)
                .map(|(_, val)| val),
            _ => None,
        }
    }
    fn text(&self) -> Option<String> {
        if let Self::Bytes(bytes) = self {
            let result: String = String::from_utf8_lossy(bytes)
                .chars()
                .filter(|c| !c.is_control())
                .take(420)
                .collect();
            Some(result)
        } else {
            None
        }
    }
    fn number(&self) -> Option<u64> {
        if let Self::Integer(n) = self {
            Some(*n)
        } else {
            None
        }
    }
    fn list(&self) -> Option<&[Self]> {
        if let Self::List(list) = self {
            Some(list)
        } else {
            None
        }
    }
}

fn bencode<'a>(data: &mut &'a [u8], depth: u8, nodes: &mut usize) -> Option<Benc<'a>> {
    if depth > 18 || *nodes > 100_000 {
        return None;
    }
    *nodes += 1;
    match *data.first()? {
        b'i' => {
            let end = data.iter().position(|&b| b == b'e')?;
            let num = std::str::from_utf8(&data[1..end]).ok()?.parse().ok()?;
            *data = &data[end + 1..];
            Some(Benc::Integer(num))
        }
        b'l' => {
            *data = &data[1..];
            let mut list = Vec::new();
            while data.first() != Some(&b'e') {
                list.push(bencode(data, depth + 1, nodes)?);
            }
            *data = &data[1..];
            Some(Benc::List(list))
        }
        b'd' => {
            *data = &data[1..];
            let mut fields = Vec::new();
            while data.first() != Some(&b'e') {
                let Benc::Bytes(key) = bencode(data, depth + 1, nodes)? else {
                    return None;
                };
                fields.push((key, bencode(data, depth + 1, nodes)?));
            }
            *data = &data[1..];
            Some(Benc::Dict(fields))
        }
        b'0'..=b'9' => {
            let end = data.iter().take(10).position(|&b| b == b':')?;
            let n = std::str::from_utf8(&data[..end])
                .ok()?
                .parse::<usize>()
                .ok()?;
            let end = end + 1;
            let bytes = data.get(end..end.checked_add(n)?)?;
            *data = &data[end + n..];
            Some(Benc::Bytes(bytes))
        }
        _ => None,
    }
}

fn parse_preview_torrent(path: &str) -> Result<(String, Vec<Value>), String> {
    use std::io::Read;
    use std::path::Path;
    const LIMIT: u64 = 32 * 1024 * 1024;
    let path = Path::new(path);
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("torrent"))
        || path.to_string_lossy().starts_with(r"\\")
    {
        return Err("Choose a local .torrent file.".to_owned());
    }
    let file = std::fs::File::open(path).map_err(|_| "Couldn’t open the torrent file.")?;
    if !file.metadata().map(|meta| meta.is_file()).unwrap_or(false) {
        return Err("Choose a regular torrent file.".to_owned());
    }
    let mut data = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|_| "Couldn’t read the torrent file.")?;
    if data.len() as u64 > LIMIT {
        return Err("Torrent files must be 32 MiB or smaller.".to_owned());
    }
    let mut pending = data.as_slice();
    let root = bencode(&mut pending, 0, &mut 0)
        .filter(|_| pending.is_empty())
        .ok_or("Invalid torrent file.")?;
    let info = root
        .get(b"info")
        .ok_or("The torrent does not contain an info dictionary.")?;
    let name = info
        .get(b"name.utf-8")
        .or_else(|| info.get(b"name"))
        .and_then(Benc::text)
        .filter(|s| !s.is_empty())
        .ok_or("The torrent has no filename.")?;
    let files = if let Some(files) = info.get(b"files").and_then(Benc::list) {
        files
            .iter()
            .take(10_000)
            .enumerate()
            .filter_map(|(i, file)| {
                let name = file
                    .get(b"path.utf-8")
                    .or_else(|| file.get(b"path"))?
                    .list()?
                    .iter()
                    .filter_map(Benc::text)
                    .collect::<Vec<_>>()
                    .join("/");
                let size = file.get(b"length")?.number()?;
                Some(json!({"index":i,"path":name,"name":name,"size":size,"priority":1,"done":0}))
            })
            .collect::<Vec<_>>()
    } else {
        info.get(b"length")
            .and_then(Benc::number)
            .map(|size| {
                vec![json!({"index":0,"path":name,"name":name,"size":size,"priority":1,"done":0})]
            })
            .unwrap_or_default()
    };
    if files.is_empty() {
        return Err("The torrent file list is unavailable.".to_owned());
    }
    Ok((name, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_http_and_held_torrent_share_a_bulk_network_choice() {
        let mut demo = Demo::default();
        let torrent = demo
            .download_call(
                "add_download",
                &json!({
                    "source": "magnet:?xt=urn:btih:1cc231c2ecac7361b76a4ce57ab917c8e665bf50",
                    "chooseFiles": true,
                    "networks": ["wifi"]
                }),
            )
            .unwrap();
        let torrent_id = torrent["id"].as_str().unwrap();
        let downloads = |demo: &Demo| demo.state["downloads"].clone();
        assert_eq!(downloads(&demo)[3]["networks"], json!(["wifi"]));

        let before = downloads(&demo);
        let invalid = json!({"ids":["paused","active",torrent_id],"networks":["ethernet"]});
        assert!(demo
            .download_call("set_download_networks", &invalid)
            .is_err());
        assert_eq!(downloads(&demo), before);

        for routes in [json!(["ethernet"]), json!([])] {
            demo.apply(Action(
                "set_download_networks",
                json!({
                    "ids": ["paused", torrent_id], "networks": routes
                }),
            ));
            let after = downloads(&demo);
            for index in [1, 3] {
                let mut expected = before[index].clone();
                expected["networks"] = routes.clone();
                assert_eq!(after[index], expected);
            }
            assert_eq!(demo.state["notice"], "Download networks saved.");
        }
    }

    #[test]
    fn desktop_theme_defaults_to_midnight_and_rejects_invalid_values() {
        assert_eq!(
            DesktopTheme::from_state(&json!({"live": true})),
            DesktopTheme::Midnight
        );
        assert_eq!(DesktopTheme::from_state(&json!({})), DesktopTheme::Midnight);
        let mut demo = Demo::default();
        demo.apply(Action("set_desktop_theme", json!({"theme":"classic"})));
        demo.apply(Action("set_desktop_theme", json!({"theme":"unknown"})));
        assert_eq!(DesktopTheme::from_state(&demo.state), DesktopTheme::Classic);
    }

    #[test]
    fn demo_torrent_overview_uses_bounded_peer_counts_and_piece_samples() {
        let item = json!({"peers": 12, "done": 15, "total": 60, "rate": 1_200, "up_rate": 240});
        let detail = torrent_detail_demo(&item, "overview");
        let peers = detail["peers"].as_array().unwrap();
        assert_eq!(peers.len(), 12);
        assert_eq!(peers[0]["demoCountry"], "US");
        assert_eq!(peers[11]["demoCountry"], "ES");
        assert!(bytes(&peers[0]["down"]) > bytes(&peers[11]["down"]));
        assert_eq!(detail["pieces"].as_array().unwrap().len(), 120);
        assert!(detail["files"].as_array().unwrap().is_empty());
        assert!(detail["trackers"].as_array().unwrap().is_empty());

        let many = torrent_detail_demo(&json!({"peers": u64::MAX}), "overview");
        assert_eq!(many["peers"].as_array().unwrap().len(), 64);
    }

    #[test]
    fn reorder_moves_the_network_to_the_targets_original_index() {
        let ids = ["a", "b", "c", "d"].map(str::to_owned);
        assert_eq!(
            reordered_networks(&ids, &json!({"id":"a", "target":"c"}))
                .unwrap()
                .unwrap(),
            ["b", "c", "a", "d"]
        );
        assert_eq!(
            reordered_networks(&ids, &json!({"id":"d", "target":"b"}))
                .unwrap()
                .unwrap(),
            ["a", "d", "b", "c"]
        );
        assert_eq!(
            reordered_networks(&ids, &json!({"id":"a", "target":"a"})),
            Ok(None)
        );
        for args in [
            json!({"id":"old", "target":"a"}),
            json!({"id":"a", "target":"old"}),
        ] {
            assert_eq!(reordered_networks(&ids, &args), Err(NETWORK_ORDER_STALE));
        }
    }

    #[test]
    fn demo_display_order_keeps_colors_and_routing_through_a_tick() {
        let mut demo = Demo::default();
        let mut baseline = Demo {
            state: demo.state.clone(),
            ..Demo::default()
        };
        let args = json!({"id":"ethernet", "target":"wifi"});
        demo.apply(Action("reorder_network", args));
        assert_eq!(network_ids(&demo.state), ["wifi", "ethernet"]);

        let now = unix_ms();
        demo.step(now);
        baseline.step(now);
        assert_eq!(demo.state["links"][0], baseline.state["links"][1]);
        assert_eq!(demo.state["links"][1], baseline.state["links"][0]);
        for key in ["apps", "downloads", "settings", "history"] {
            assert_eq!(demo.state[key], baseline.state[key]);
        }
    }

    #[test]
    fn history_stays_bounded_and_tick_is_throttled() {
        let mut demo = Demo::default();
        for _ in 0..5 {
            demo.tick();
        }
        assert_eq!(demo.sample, HISTORY as u64 - 1);
        demo.step(unix_ms());
        assert_eq!(demo.state["history"].as_array().unwrap().len(), HISTORY);
        assert_ne!(
            demo.state["links"][0]["down"],
            demo.state["links"][1]["down"]
        );
    }

    #[test]
    fn cap_pause_and_app_lock_change_eligibility() {
        let mut demo = Demo::default();
        demo.apply(Action("set_budget", json!({"id":"ethernet","limitGb":2.0})));
        assert_eq!(demo.state["links"][0]["state"]["kind"], "capped");
        assert_eq!(demo.state["apps"][1]["active"], 0);
        demo.apply(Action("temporary_pause", json!({"id":"wifi","minutes":15})));
        assert_eq!(demo.state["links"][1]["usable"], false);
        demo.apply(Action("system_wide", json!({"on":true})));
        assert_eq!(demo.state["system"]["on"], false);
        demo.apply(Action(
            "set_budget",
            json!({"id":"ethernet","limitGb":null}),
        ));
        demo.apply(Action("system_wide", json!({"on":true})));
        assert_eq!(demo.state["system"]["on"], true);
        demo.apply(Action("dismiss", json!({})));
        assert!(demo.state["notice"].is_null());
    }

    #[test]
    fn program_fallback_uses_whole_pc_when_enabled() {
        let mut demo = Demo::default();
        demo.apply(Action(
            "temporary_pause",
            json!({"id":"ethernet","minutes":15}),
        ));
        demo.apply(Action(
            "save_app_rule",
            json!({"rule": {
                "id":"player", "networks":["ethernet"], "fallback":true
            }}),
        ));
        assert_eq!(demo.state["apps"][1]["by"][""], 1);
        demo.apply(Action("system_wide", json!({"on":true})));
        assert_eq!(demo.state["apps"][1]["by"][""], 0);
        assert_eq!(demo.state["apps"][1]["by"]["wifi"], 2);
    }

    #[test]
    fn preview_http_download_keeps_the_expected_checksum() {
        let mut demo = Demo::default();
        let checksum = "AB".repeat(32);
        let source = "https://downloads.example.invalid/preview-checksum.zip";
        demo.apply(Action(
            "add_download",
            json!({"source": source, "sha256": format!(" {checksum} ")}),
        ));
        let downloads = array(&demo.state, "downloads");
        let queued = downloads
            .iter()
            .find(|row| row["source"] == source)
            .unwrap();
        assert_eq!(queued["sha256"], checksum.to_ascii_lowercase());
        assert_eq!(queued["status"], "queued");

        let malformed = demo.download_call(
            "add_download",
            &json!({"source": "https://downloads.example.invalid/malformed.zip", "sha256": "ab"}),
        );
        assert_eq!(
            malformed.unwrap_err(),
            "A SHA-256 is 64 hexadecimal characters"
        );
    }

    // @personal-begin
    #[test]
    fn catalog_folder_prompt_pause_and_resume() {
        let mut demo = Demo::default();
        demo.apply(Action(
            "search",
            json!({"query":"gutenberg","category":"books"}),
        ));
        let hits = demo.state["search"]["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        let magnet = hits[0]["magnet"].clone();
        demo.apply(Action("set_ask_download_folder", json!({"on":true})));
        demo.apply(Action("download_hit", json!({"magnet":magnet})));
        assert_eq!(demo.state["downloads"].as_array().unwrap().len(), 3);
        demo.apply(Action(
            "download_hit",
            json!({"magnet":magnet,"dir":VIDEO_FOLDER}),
        ));
        let index = 3;
        assert_eq!(demo.state["downloads"][index]["dir"], VIDEO_FOLDER);
        assert_eq!(demo.state["downloads"][index]["hold"], "files");
        let id = demo.state["downloads"][index]["id"].clone();
        demo.apply(Action(
            "confirm_torrent",
            json!({"id":id,"priorities":[1],"start":false}),
        ));
        demo.step(unix_ms());
        assert_eq!(demo.state["downloads"][index]["done"], 0);
        demo.apply(Action("resume_download", json!({"id":id})));
        demo.step(unix_ms());
        assert!(bytes(&demo.state["downloads"][index]["done"]) > 0);
    }

    #[test]
    fn private_indexer_preview_keeps_keys_out_of_state_and_exercises_page_only_downloads() {
        let mut demo = Demo::default();
        demo.apply(Action("save_indexer", json!({
            "name":"Private library","url":"http://localhost:4321/torznab?api%6bey=synthetic-test-key",
            "apiKey":"synthetic-test-key"
        })));
        let indexer = demo.state["search"]["settings"]["indexers"][0].clone();
        assert_eq!(indexer["url"], "http://localhost:4321/torznab");
        assert!(!demo.state.to_string().contains("synthetic-test-key"));
        demo.apply(Action(
            "search",
            json!({"query":"private","category":"apps"}),
        ));
        let hit = demo.state["search"]["hits"][0].clone();
        assert_eq!(hit["magnet"], "");
        assert_eq!(hit["providerId"], indexer["id"]);
        demo.apply(Action(
            "download_hit",
            json!({
                "magnet":hit["magnet"],"page":hit["magnetPage"],"pageKey":hit["magnetPageKey"],
                "providerId":hit["providerId"],"name":hit["name"],"chooseFiles":true
            }),
        ));
        assert_eq!(demo.state["downloads"][3]["hold"], "files");
        assert_eq!(demo.state["transfer"]["openDownloads"], true);
        assert_eq!(
            demo.state["transfer"]["autoFiles"][0],
            demo.state["downloads"][3]["id"]
        );
    }
    // @personal-end

    #[test]
    fn overnight_schedule_belongs_to_the_day_the_window_starts() {
        let window = json!({"enabled":true,"start":1380,"end":420,"days":[false,false,false,false,true,false,false]});
        assert!(schedule_open_at(&window, 4, 1380));
        assert!(schedule_open_at(&window, 5, 419));
        assert!(!schedule_open_at(&window, 5, 420));
        assert!(!schedule_open_at(&window, 5, 1380));
    }

    #[test]
    fn explorer_failure_preserves_the_copyable_path_and_fallback_reason() {
        let mut state = json!({"live":true,"transfer":{}});
        let args = json!({"id":"finished"});
        assert!(publish_transfer_result(
            &mut state,
            "reveal_download",
            &args,
            Err("File Explorer can only open a local folder.".to_owned())
        ));
        assert_eq!(state["transfer"]["reveal"]["fallbackId"], "finished");
        assert!(publish_transfer_result(
            &mut state,
            "download_path",
            &args,
            Ok(json!({"path":r"C:\Downloads\example.zip"}))
        ));
        assert_eq!(
            state["transfer"]["reveal"]["path"],
            r"C:\Downloads\example.zip"
        );
        assert_eq!(
            state["transfer"]["reveal"]["note"],
            "File Explorer can only open a local folder."
        );
        ack_transfer(&mut state, &json!({"reveal":true}));
        assert!(state["transfer"]["reveal"].is_null());
    }
}
