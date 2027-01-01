//! Torrent search. Remote requests leave through TwinTunnel's own SOCKS proxy,
//! so they use the same networks, tunnels and rules as everything else. Indexers on this
//! machine or the local network are reached directly, since no tunnel can reach them.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ttsearch::torznab::Indexer;
use ttsearch::catalog::Site;
use sha2::{Digest,Sha256};

// Only the reviewed, data-only catalog can supply requests or selectors. No arbitrary
// web destinations from a downloaded file. Torznab addresses retain their own checks.
fn check_catalog(sites: &[Site]) -> Result<()> {
    if sites.is_empty() { return Ok(()); }
    let digest = hex::encode(Sha256::digest(serde_json::to_vec(sites)?));
    ensure!(digest == "8b7ace1f4804896131b6a85bfd91ac6e1294af869f17ac7e13282271f05524e3",
        "Unrecognized catalog. Use an unmodified provider pack supported by this build.");
    for site in sites { site.check()?; }
    Ok(())
}

use base64::Engine as _;
use std::io::{Cursor, Read, Write};

const MAX_PROVIDER_ZIP: usize = 128 * 1024;
const MAX_INDEXERS: usize = 32;
const PROVIDERS_ENTRY: &str = "twintunnel-providers.json";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProviderBundle {
    version: u8,
    providers: Vec<ProviderAddress>,
    #[serde(default, skip_serializing_if="Vec::is_empty")]
    catalog: Vec<Site>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProviderAddress {
    name: String,
    url: String,
}

fn indexer_address(input: &str) -> Result<url::Url> {
    anyhow::ensure!(input.len() <= 2048, "Indexer address is too long");
    let parsed = url::Url::parse(input).map_err(|_| anyhow!("Enter a valid Torznab feed address"))?;
    anyhow::ensure!(matches!(parsed.scheme(), "http" | "https") && parsed.has_host()
        && parsed.username().is_empty() && parsed.password().is_none()
        && parsed.query().is_none() && parsed.fragment().is_none(), "Enter the feed address without credentials or query. Use the separate API key field");
    ensure!(parsed.as_str().len() <= 2048, "Indexer address is too long after encoding");
    Ok(parsed)
}

fn provider_bundle(data: &str) -> Result<ProviderBundle> {
    ensure!(data.len() <= MAX_PROVIDER_ZIP.div_ceil(3) * 4, "Provider file is too large");
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).context("Invalid provider ZIP")?;
    ensure!(bytes.len() <= MAX_PROVIDER_ZIP, "Provider file is too large");
    let json = if bytes.starts_with(b"PK") {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).context("Invalid provider ZIP")?;
        ensure!(zip.len() == 1, "The ZIP must contain only {PROVIDERS_ENTRY}");
        let file = zip.by_index(0)?;
        ensure!(file.is_file() && file.name()? == PROVIDERS_ENTRY, "The ZIP must contain only {PROVIDERS_ENTRY}");
        let mut json = Vec::new();
        file.take((MAX_PROVIDER_ZIP + 1) as u64).read_to_end(&mut json)?;
        ensure!(json.len() <= MAX_PROVIDER_ZIP, "Provider file is too large");
        json
    } else { bytes };
    let json = json.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&json);
    let bundle: ProviderBundle = serde_json::from_slice(json).context("Invalid provider list")?;
    ensure!(bundle.version == (if bundle.catalog.is_empty() { 1 } else { 2 }) && bundle.providers.len() <= MAX_INDEXERS, "Unsupported provider list version or size");
    check_catalog(&bundle.catalog)?;
    Ok(bundle)
}


const HISTORY: usize = 30;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Prefs {
    /// Provider ids that are on. None until the user changes something: then the defaults apply,
    /// and providers added in later versions pick up their own default.
    providers: Option<Vec<String>>,
    /// Safe mode: no adult sites or results.
    safe: bool,
    /// DNS-over-HTTPS server id, or None to let the tunnel's DNS answer.
    doh: Option<String>,
    indexers: Vec<Indexer>,
    catalog: Vec<Site>,
    /// Newest first.
    history: Vec<String>,
    /// Remembers searches at all.
    keep_history: bool,
    bookmarks: Vec<Value>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { providers: None, safe: true, doh: None, indexers: vec![], catalog: vec![], history: vec![], keep_history: true, bookmarks: vec![] }
    }
}

pub struct Search {
    path: PathBuf,
    prefs: Mutex<Prefs>,
    load_error: bool,
    saving: AtomicBool,
}

fn proxy_port(listen: &str) -> &str {
    listen.rsplit(':').next().unwrap_or("1080")
}

fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(a), Ok(b)) => matches!(a.scheme(), "http" | "https") && a.origin() == b.origin(),
        _ => false,
    }
}

fn api_key_parameter(name: &str) -> bool {
    ["apikey", "jackett_apikey", "api_key"].iter().any(|k| name.eq_ignore_ascii_case(k))
}

fn bookmark_url(value: &Value, ix: Option<&Indexer>) -> Option<(url::Url, Option<String>)> {
    let mut url = url::Url::parse(value.as_str()?).ok()?;
    if !matches!(url.scheme(), "http" | "https") { return None; }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let mut key = None;
    let mut pairs = Vec::new();
    for (name, value) in url.query_pairs() {
        let api_key = api_key_parameter(&name);
        if api_key || ix.is_some_and(|ix| !ix.api_key.is_empty() && value.contains(ix.api_key.as_str())) {
            if api_key { key = Some(name.into_owned()); }
        } else {
            pairs.push((name.into_owned(), value.into_owned()));
        }
    }
    url.set_query(None);
    url.set_fragment(None);
    if !pairs.is_empty() { url.query_pairs_mut().extend_pairs(pairs); }
    if ix.is_some_and(|ix| !ix.api_key.is_empty() && url::form_urlencoded::parse(url.as_str().as_bytes())
        .any(|(name, value)| name.contains(ix.api_key.as_str()) || value.contains(ix.api_key.as_str()))) {
        return None;
    }
    Some((url, key))
}

fn clean_indexer_hit(hit: &mut ttsearch::Hit, ix: &Indexer) {
    if let Some(page) = hit.magnet_page.take() {
        let own_origin = same_origin(&ix.url, &page);
        if let Some((url, key_name)) = bookmark_url(&json!(page), Some(ix)) {
            hit.magnet_page = Some(url.to_string());
            hit.magnet_page_key = if own_origin { key_name } else { None };
        }
    }
    hit.details = hit.details.take()
        .and_then(|details| bookmark_url(&json!(details), Some(ix)).map(|(url, _)| url.to_string()));
    if !ix.api_key.is_empty() {
        // An indexer may echo its request URI in a title or a magnet's tracker.
        hit.name = hit.name.replace(&ix.api_key, "[redacted]");
        if hit.magnet.contains(&ix.api_key) || url::form_urlencoded::parse(hit.magnet.as_bytes())
            .any(|(_, value)| value.contains(&ix.api_key)) {
            hit.magnet.clear();
        }
    }
}

impl Search {
    pub fn load(dir: &Path) -> Search {
        let path = dir.join("search.json");
        let prefs = crate::store::read_json_checked::<Prefs>(&path).and_then(|prefs| {
            if let Some(p) = &prefs { check_catalog(&p.catalog)?; }
            Ok(prefs)
        });
        Search {
            path,
            load_error: prefs.is_err(),
            prefs: Mutex::new(prefs.ok().flatten().unwrap_or_default()),
            saving: AtomicBool::new(false),
        }
    }

    fn check_loaded(&self) -> Result<()> {
        if self.load_error {
            bail!("Couldn't load search settings. Restart TwinTunnel to try again.");
        }
        Ok(())
    }

    fn change(&self, clear_history: bool, f: impl FnOnce(&mut Prefs) -> Result<()>) -> Result<()> {
        self.check_loaded()?;
        if self.saving.swap(true, Ordering::AcqRel) {
            bail!("Search settings are being saved. Try again.");
        }
        let result = (|| {
            let mut next = self.prefs.lock().unwrap().clone();
            f(&mut next)?;
            let bytes = serde_json::to_vec_pretty(&next)?;
            if clear_history {
                // Clean the recovery copies before publishing, so a failed cleanup is reported.
                let current = crate::store::current(&self.path);
                let parked = self.path.with_extension("json.new");
                let stale = if current == self.path { &parked } else { &self.path };
                crate::store::replace(&self.path.with_extension("json.bak"), &bytes)?;
                match std::fs::remove_file(stale) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => bail!("Couldn't clear the search history backup"),
                }
                crate::store::replace(&current, &bytes)?;
            } else {
                crate::store::write_atomic(&self.path, &bytes)?;
            }
            *self.prefs.lock().unwrap() = next;
            Ok(())
        })();
        self.saving.store(false, Ordering::Release);
        result
    }

    fn enabled(p: &Prefs) -> Vec<String> {
        p.providers.clone().unwrap_or_else(ttsearch::default_providers)
    }

    /// Everything the search screen's settings show.
    pub fn settings(&self) -> Result<Value> {
        self.check_loaded()?;
        let p = self.prefs.lock().unwrap();
        let on = Self::enabled(&p);
        let list: Vec<Value> = p.catalog.iter().map(|site| {
            let origin = site.origin().unwrap_or_default();
            json!({"id":site.key(),"name":site.name,"categories":[site.group],"url":origin,
                "note":origin,"nsfw":site.group=="porn","cloudflare":false,
                "on":on.contains(&site.key())})
        }).collect();
        Ok(json!({
            "providers": list,
            "safe": p.safe,
            "doh": p.doh,
            "dohServers": ttsearch::doh::SERVERS,
            "indexers": p.indexers.iter().map(|i| json!({ "id": i.id, "name": i.name, "url": i.url, "categories": i.categories, "on": i.on, "local": ttsearch::torznab::is_local(&i.url) })).collect::<Vec<_>>(),
            "history": p.history,
            "keepHistory": p.keep_history,
            "bookmarks": p.bookmarks,
        }))
    }

    pub fn set_provider(&self, id: &str, on: bool) -> Result<()> {
        self.change(false, |p| {
            ensure!(p.catalog.iter().any(|site| site.key()==id), "Unknown search provider");
            let mut list = Self::enabled(p);
            list.retain(|x| x != id);
            if on {
                list.push(id.to_string());
            }
            p.providers = Some(list);
            Ok(())
        })
    }

    pub fn set_options(&self, args: &Value) -> Result<()> {
        self.change(args.get("keepHistory").and_then(Value::as_bool) == Some(false), |p| {
            if let Some(s) = args.get("safe").and_then(Value::as_bool) {
                p.safe = s;
            }
            if let Some(d) = args.get("doh") {
                p.doh = match d.as_str() {
                    None | Some("") | Some("off") => None,
                    Some(id) if ttsearch::doh::server(id).is_some() => Some(id.to_string()),
                    Some(id) => bail!("unknown DNS-over-HTTPS server {id}"),
                };
            }
            if let Some(k) = args.get("keepHistory").and_then(Value::as_bool) {
                p.keep_history = k;
                if !k {
                    p.history.clear();
                }
            }
            Ok(())
        })
    }

    pub fn forget_history(&self, query: Option<&str>) -> Result<()> {
        self.change(true, |p| {
            match query {
                Some(q) => p.history.retain(|h| h != q),
                None => p.history.clear(),
            }
            Ok(())
        })
    }

    // ---- clients ----

    fn tunnel_client(&self, listen: &str, redirects: Policy, scoped_proxy: Option<&str>) -> Result<reqwest::Client> {
        let port = proxy_port(listen);
        let proxy = |scheme: &str, automatic: &str| -> Result<reqwest::Proxy> {
            let Some(scoped) = scoped_proxy else {
                return Ok(reqwest::Proxy::all(format!("{scheme}://{automatic}:x@127.0.0.1:{port}"))?);
            };
            let mut url = url::Url::parse(scoped).map_err(|_| anyhow!("The torrent proxy address is invalid"))?;
            url.set_scheme(scheme).map_err(|()| anyhow!("The torrent proxy address is invalid"))?;
            reqwest::Proxy::all(url).map_err(|_| anyhow!("The torrent proxy address is invalid"))
        };
        let doh = self.prefs.lock().unwrap().doh.clone().and_then(|d| ttsearch::doh::server(&d));
        let b = ttsearch::client_builder().redirect(redirects);
        Ok(match doh {
            // names resolved by the DoH server (asked through the tunnels), then reached by address
            Some(server) => {
                let http = ttsearch::client_builder().redirect(Policy::none()).proxy(proxy("socks5h", "search-dns")?).build()?;
                b.proxy(proxy("socks5", "search")?).dns_resolver(std::sync::Arc::new(ttsearch::doh::Doh::new(server, http))).build()?
            }
            None => b.proxy(proxy("socks5h", "search")?).build()?,
        })
    }

    fn local_client() -> Result<reqwest::Client> {
        Ok(ttsearch::client_builder().no_proxy().redirect(Policy::none()).build()?)
    }

    pub async fn run(&self, listen: &str, query: &str, category: &str) -> Result<ttsearch::Outcome> {
        self.check_loaded()?;
        let client = self.tunnel_client(listen, Policy::limited(8), None)?;
        let local = Self::local_client()?;
        let indexer_tunnel = self.tunnel_client(listen, Policy::none(), None)?;
        let query = query.trim();
        let keep_history = self.prefs.lock().unwrap().keep_history;
        if !query.is_empty() && keep_history {
            let _ = self.change(false, |p| {
                if p.keep_history {
                    p.history.retain(|h| !h.eq_ignore_ascii_case(query));
                    p.history.insert(0, query.to_string());
                    p.history.truncate(HISTORY);
                }
                Ok(())
            });
        }
        let (enabled, safe, indexers, catalog) = {
            let p = self.prefs.lock().unwrap();
            (Self::enabled(&p), p.safe, p.indexers.clone(), p.catalog.clone())
        };
        let plan = ttsearch::Plan {
            category: ttsearch::Category::parse(category),
            enabled: &enabled,
            catalog: &catalog,
            safe,
            indexers: &indexers,
            local: &local,
            indexer_tunnel: &indexer_tunnel,
            per_provider: Duration::from_secs(25),
        };
        let mut outcome = ttsearch::search(&client, query, &plan).await;
        for hit in &mut outcome.hits {
            let Some(ix) = indexers.iter().find(|ix| hit.provider_id.strip_prefix("torznab:") == Some(ix.id.as_str())) else { continue };
            clean_indexer_hit(hit, ix);
        }
        Ok(outcome)
    }

    /// The magnet for a result listed without one, or the .torrent file it links to.
    pub async fn resolve(&self, listen: &str, page: &str, provider: Option<&str>, key: Option<&str>, scoped_proxy: Option<&str>) -> Result<ttsearch::Resolved> {
        if scoped_proxy.is_some() && ttsearch::torznab::is_local(page) {
            bail!("A local indexer result requires automatic networks. Use a magnet link or .torrent file to choose networks");
        }
        let (page, local_origin) = {
            let p = self.prefs.lock().unwrap();
            let configured = Self::indexer(&p, provider);
            let ix = configured.filter(|ix| same_origin(&ix.url, page))
                .or_else(|| {
                    if configured.is_some() || !provider.is_some_and(|id| id.starts_with("torznab:")) { return None; }
                    let mut matches = p.indexers.iter().filter(|ix| same_origin(&ix.url, page));
                    let ix = matches.next()?;
                    matches.all(|other| other.api_key == ix.api_key).then_some(ix)
                });
            let origin = configured.or(ix).filter(|ix| ttsearch::torznab::is_local(&ix.url))
                .and_then(|ix| url::Url::parse(ix.url.trim()).ok()).map(|u| u.origin());
            let mut url = url::Url::parse(page).map_err(|_| anyhow!("Invalid result link"))?;
            if let Some(configured) = configured.filter(|ix| !ix.api_key.is_empty() && !same_origin(&ix.url, page))
                && url.query_pairs().any(|(_, v)| v == configured.api_key.as_str())
            {
                bail!("The indexer link contains its API key for another site");
            }
            if let Some(key) = key {
                if !api_key_parameter(key) { bail!("Invalid indexer link"); }
                let ix = ix.ok_or_else(|| anyhow!("Search the indexer again to get a current download link"))?;
                url.query_pairs_mut().append_pair(key, &ix.api_key);
            }
            (url, origin)
        };
        let tunnel = self.tunnel_client(listen, Policy::none(), scoped_proxy)?;
        if scoped_proxy.is_some() {
            ttsearch::resolve(&tunnel, &tunnel, None, page.as_str(), is_torrent).await
        } else {
            ttsearch::resolve(&tunnel, &Self::local_client()?, local_origin, page.as_str(), is_torrent).await
        }
    }

    // ---- indexers ----

    pub async fn check_indexer(&self, listen: &str, url: &str, key: &str) -> Result<Vec<ttsearch::Category>> {
        let url = url.trim();
        indexer_address(url)?;
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            bail!("The address should start with http:// or https://");
        }
        let tunnel = self.tunnel_client(listen, Policy::none(), None)?;
        let local = Self::local_client()?;
        tokio::time::timeout(ttsearch::REQUEST_DEADLINE, ttsearch::torznab::check(&tunnel, &local, url, key.trim()))
            .await.map_err(|_| anyhow!("Indexer check timed out"))?
    }

    pub async fn save_indexer(&self, listen: &str, args: &Value) -> Result<()> {
        let name = args.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let url = args.get("url").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let key = args.get("apiKey").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let id = args.get("id").and_then(Value::as_str).map(str::to_string);
        ensure!(!name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control), "Enter an indexer name up to 128 bytes");
        ensure!(key.len() <= 512, "The API key is too long");
        // an edit may keep the old key on the same origin
        let key = if key.is_empty() {
            let p = self.prefs.lock().unwrap();
            let ix = p.indexers.iter().find(|i| Some(&i.id) == id.as_ref()).ok_or_else(|| anyhow!("Enter the API key"))?;
            if !same_origin(&ttsearch::torznab::api_url(&ix.url), &ttsearch::torznab::api_url(&url)) {
                bail!("Enter the API key for the new address");
            }
            ix.api_key.clone()
        } else {
            key
        };
        ensure!(!key.is_empty(), "Enter your own API key for this provider");
        let categories = self.check_indexer(listen, &url, &key).await?;
        self.change(false, |p| {
            let ix = Indexer { id: id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string()), name, url, api_key: key, categories, on: true };
            match p.indexers.iter_mut().find(|i| i.id == ix.id) {
                Some(old) => {
                    let on = old.on || old.api_key.is_empty();
                    *old = ix;
                    old.on = on;
                }
                None => {
                    ensure!(p.indexers.len() < MAX_INDEXERS, "Remove an indexer before adding another");
                    p.indexers.push(ix);
                }
            }
            Ok(())
        })
    }

    pub fn export_indexers(&self) -> Result<String> { self.export_pack(false) }

    pub fn export_pack(&self, as_json: bool) -> Result<String> {
        self.check_loaded()?;
        let p = self.prefs.lock().unwrap();
        ensure!(p.indexers.len() <= MAX_INDEXERS, "Remove extra indexers before exporting. A provider ZIP supports 32 entries.");
        let providers = p.indexers.iter().map(|ix| {
            let name = ix.name.trim();
            ensure!(!name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control),
                "Edit any long or empty provider names before exporting");
            let url = indexer_address(&ix.url).context("Edit any provider addresses with embedded settings before exporting")?.to_string();
            let has_key = !ix.api_key.is_empty() && (name.contains(&ix.api_key)
                || url.contains(&ix.api_key)
                || url::form_urlencoded::parse(url.as_bytes()).any(|(name, value)| name.contains(&ix.api_key) || value.contains(&ix.api_key)));
            ensure!(!has_key, "Remove API keys from provider names or addresses before exporting");
            Ok(ProviderAddress { name: name.to_owned(), url })
        }).collect::<Result<Vec<_>>>()?;
        let json = serde_json::to_vec(&ProviderBundle {
            version: if p.catalog.is_empty() { 1 } else { 2 }, providers, catalog: p.catalog.clone()
        })?;
        ensure!(json.len() <= MAX_PROVIDER_ZIP, "Provider file is too large");
        if as_json { return Ok(base64::engine::general_purpose::STANDARD.encode(json)); }
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(PROVIDERS_ENTRY, zip::write::SimpleFileOptions::default())?;
        zip.write_all(&json)?;
        let bytes = zip.finish()?.into_inner();
        ensure!(bytes.len() <= MAX_PROVIDER_ZIP, "Provider file is too large");
        Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    pub fn import_indexers(&self, data: &str) -> Result<usize> {
        let bundle = provider_bundle(data)?;
        let providers = bundle.providers.into_iter().map(|provider| {
            let name = provider.name.trim().to_owned();
            ensure!(!name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control), "Invalid provider name");
            let url = indexer_address(&provider.url)?.to_string();
            Ok((name, url))
        }).collect::<Result<Vec<_>>>()?;
        let mut added = 0;
        self.change(false, |p| {
            if !bundle.catalog.is_empty() && p.catalog.is_empty() {
                // Older private builds also have saved IDs. They must never opt a new site in.
                if let Some(enabled) = &mut p.providers { enabled.retain(|id| !id.starts_with("site:")); }
                added += bundle.catalog.len();
                p.catalog = bundle.catalog;
            }
            for (name, url) in providers {
                if p.indexers.iter().any(|ix| ttsearch::torznab::api_url(&ix.url) == ttsearch::torznab::api_url(&url)) {
                    continue;
                }
                ensure!(p.indexers.len() < MAX_INDEXERS, "Remove an indexer before importing more");
                p.indexers.push(Indexer {
                    id: uuid::Uuid::new_v4().to_string(), name, url,
                    api_key: String::new(), categories: Vec::new(), on: false,
                });
                added += 1;
            }
            Ok(())
        })?;
        Ok(added)
    }

    pub fn remove_indexer(&self, id: &str) -> Result<()> {
        self.change(false, |p| {
            p.indexers.retain(|i| i.id != id);
            Ok(())
        })
    }

    pub fn set_indexer_on(&self, id: &str, on: bool) -> Result<()> {
        self.change(false, |p| {
            let ix = p.indexers.iter_mut().find(|i| i.id == id).ok_or_else(|| anyhow!("that indexer is gone"))?;
            ensure!(!on || !ix.api_key.is_empty(), "Edit this provider and enter your API key first");
            ix.on = on;
            Ok(())
        })
    }

    // ---- bookmarks ----

    fn indexer<'a>(p: &'a Prefs, provider: Option<&str>) -> Option<&'a Indexer> {
        let id = provider?.strip_prefix("torznab:")?;
        p.indexers.iter().find(|ix| ix.id == id)
    }

    fn key_of(v: &Value) -> String {
        let ih = v.get("infoHash").and_then(Value::as_str).unwrap_or("");
        if !ih.is_empty() {
            return ih.to_string();
        }
        bookmark_url(&v["magnetPage"], None).map(|(url, _)| url.to_string())
            .unwrap_or_else(|| v["name"].as_str().unwrap_or("").to_string())
    }

    fn valid_magnet(value: &Value) -> bool {
        value.as_str().is_some_and(|m| m.starts_with("magnet:") && librqbit::Magnet::parse(m).ok().and_then(|m| m.as_id20()).is_some())
    }

    pub fn bookmark(&self, hit: Value, on: bool) -> Result<()> {
        if hit.get("name").and_then(Value::as_str).is_none_or(|n| n.is_empty()) {
            bail!("that isn't a search result");
        }
        let key = Self::key_of(&hit);
        self.change(false, |p| {
            p.bookmarks.retain(|b| Self::key_of(b) != key);
            if on {
                let mut h = hit;
                h["savedAt"] = json!(chrono::Utc::now().timestamp());
                p.bookmarks.insert(0, h);
            }
            Ok(())
        })
    }

    pub fn export_bookmarks(&self) -> Result<Value> {
        self.check_loaded()?;
        let p = self.prefs.lock().unwrap();
        let bookmarks: Vec<_> = p.bookmarks.iter().map(|b| {
            let ix = Self::indexer(&p, b["providerId"].as_str());
            let mut clean = b.clone();
            for field in ["magnetPage", "details"] {
                if let Some((url, key)) = bookmark_url(&b[field], ix) {
                    if field == "magnetPage" {
                        if let Some(key) = key { clean["magnetPageKey"] = json!(key); }
                    }
                    clean[field] = json!(url.as_str());
                } else {
                    clean[field] = Value::Null;
                }
            }
            clean
        }).collect();
        Ok(json!({ "app": "TwinTunnel", "kind": "search-bookmarks", "version": 1, "bookmarks": bookmarks }))
    }

    /// Adds bookmarks from an export (this app's, or a plain list of results).
    pub fn import_bookmarks(&self, data: &Value) -> Result<(usize, usize, usize)> {
        let list = data.get("bookmarks").or(Some(data)).and_then(Value::as_array).ok_or_else(|| anyhow!("That file has no bookmarks"))?;
        let (mut added, mut duplicates, mut invalid) = (0, 0, 0);
        self.change(false, |p| {
            let mut keys: HashSet<_> = p.bookmarks.iter().map(Self::key_of).collect();
            for b in list {
                let magnet = Self::valid_magnet(&b["magnet"]);
                let ok = b["name"].as_str().is_some_and(|n| !n.trim().is_empty())
                    && (magnet || bookmark_url(&b["magnetPage"], None).is_some());
                if !ok {
                    invalid += 1;
                } else if !keys.insert(Self::key_of(b)) {
                    duplicates += 1;
                } else {
                    let mut b = b.clone();
                    if !magnet { b["magnet"] = json!(""); }
                    p.bookmarks.push(b);
                    added += 1;
                }
            }
            Ok(())
        })?;
        Ok((added, duplicates, invalid))
    }
}

fn is_torrent(bytes: &[u8]) -> bool {
    librqbit::torrent_from_bytes(bytes).is_ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn provider_json_requires_supported_versions_and_known_catalogs() {
        let dir = tmp();
        let search = Search::load(&dir);
        let encode = |v: Value| base64::engine::general_purpose::STANDARD.encode(v.to_string());
        for v in [
            json!({"version":2,"providers":[],"catalog":[]}),
            json!({"version":1,"providers":[{"name":"Invalid","url":"file:///bad"}]}),
            json!({"version":1,"providers":[],"code":"invalid"}),
            json!({"version":2,"providers":[],"catalog":[{"id":"test","name":"test","url":"https://example.org","kind":"html","group":"all","row":"p","title":"a","size":"","seeds":""}]}),
        ] { assert!(search.import_indexers(&encode(v)).is_err()); }
        let v = json!({"version":1,"providers":[{"name":"Test","url":"https://example.org/api"}]});
        assert_eq!(search.import_indexers(&encode(v)).unwrap(),1);
        assert_eq!(search.import_indexers(&search.export_pack(true).unwrap()).unwrap(),0);
        assert_eq!(search.settings().unwrap()["indexers"][0]["on"],false);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "requires external, unbundled catalog"]
    fn external_catalog_round_trip() {
        let folder = PathBuf::from(std::env::var_os("TT_CATALOG_TEST").unwrap());
        for ext in ["json", "zip"] {
            let dir = tmp();
            let search = Search::load(&dir);
            let pack = std::fs::read(folder.join(format!("TwinTunnel-Providers.{ext}"))).unwrap();
            let data = base64::engine::general_purpose::STANDARD.encode(pack);
            assert_eq!(search.import_indexers(&data).unwrap(),49);
            let settings=search.settings().unwrap();
            let sites=settings["providers"].as_array().unwrap();
            assert!(sites.iter().all(|s|s["on"]==false));
            search.set_provider(sites[0]["id"].as_str().unwrap(),true).unwrap();
            assert_eq!(search.import_indexers(&data).unwrap(),0);
            let saved = Search::load(&dir);
            assert_eq!(saved.settings().unwrap()["providers"][0]["on"],true);
            let dir2=tmp();
            let copy=Search::load(&dir2);
            assert_eq!(copy.import_indexers(&saved.export_pack(ext=="zip").unwrap()).unwrap(),49);
            assert_eq!(copy.settings().unwrap()["providers"][0]["on"],false);
            let _=std::fs::remove_dir_all(dir);
            let _=std::fs::remove_dir_all(dir2);
        }
    }


    #[test]
    fn provider_zip_round_trip_never_imports_keys_or_enables_indexers() {
        let temp = std::env::temp_dir().join(format!("tt-provider-bundle-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&temp).unwrap();
        let search = Search::load(&temp);
        search.change(false, |prefs| {
            prefs.indexers.push(Indexer {
                id: "original".into(), name: "Fixture".into(), url: "http://127.0.0.1:9117/test/api".into(),
                api_key: "fixture-secret".into(), categories: vec![], on: true,
            });
            Ok(())
        }).unwrap();
        let encoded = search.export_indexers().unwrap();
        let list = provider_bundle(&encoded).unwrap();
        assert_eq!(list.providers.len(), 1);
        assert!(!serde_json::to_string(&list).unwrap().contains("fixture-secret"));
        search.remove_indexer("original").unwrap();
        assert_eq!(search.import_indexers(&encoded).unwrap(), 1);
        assert_eq!(search.import_indexers(&encoded).unwrap(), 0);
        let id = search.settings().unwrap()["indexers"][0]["id"].as_str().unwrap().to_owned();
        assert_eq!(search.settings().unwrap()["indexers"][0]["on"], false);
        assert!(search.set_indexer_on(&id, true).is_err());
        assert!(provider_bundle(&"a".repeat(200_000)).is_err());
        let _ = std::fs::remove_dir_all(&temp);
    }

    use super::*;
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}};

    fn tmp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tt-search-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn request(listener: &TcpListener) -> (TcpStream, String) {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            bytes.push(stream.read_u8().await.unwrap());
        }
        (stream, String::from_utf8(bytes).unwrap())
    }

    #[tokio::test]
    async fn selected_search_result_uses_the_scoped_proxy_for_every_request() {
        tokio::time::timeout(Duration::from_secs(8), async {
            let dir = tmp();
            let search = Search::load(&dir);
            let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let listen = proxy.local_addr().unwrap().to_string();
            let scope = format!("socks5h://torrent:test-only@{listen}");
            let local_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let local = format!("http://{}/file", local_origin.local_addr().unwrap());
            let rejected = search.resolve(&listen, &local, None, None, Some(&scope)).await.err().unwrap();
            assert!(rejected.to_string().contains("A local indexer result requires automatic networks"));
            let magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567";
            let fake = tokio::spawn(async move {
                for (path, redirect) in [("/start", local.as_str()), ("/file", magnet)] {
                    let (mut stream, _) = proxy.accept().await.unwrap();
                    assert_eq!(stream.read_u8().await.unwrap(), 5);
                    let mut methods = vec![0; stream.read_u8().await.unwrap() as usize];
                    stream.read_exact(&mut methods).await.unwrap();
                    assert!(methods.contains(&2));
                    stream.write_all(&[5, 2]).await.unwrap();
                    assert_eq!(stream.read_u8().await.unwrap(), 1);
                    for value in [b"torrent".as_slice(), b"test-only".as_slice()] {
                        let mut field = vec![0; stream.read_u8().await.unwrap() as usize];
                        stream.read_exact(&mut field).await.unwrap();
                        assert_eq!(field, value);
                    }
                    stream.write_all(&[1, 0]).await.unwrap();
                    let mut request = [0; 4];
                    stream.read_exact(&mut request).await.unwrap();
                    assert_eq!(request[..3], [5, 1, 0]);
                    let addr_len = match request[3] {
                        1 => 4,
                        3 => stream.read_u8().await.unwrap() as usize,
                        other => panic!("Unexpected SOCKS address type {other}"),
                    };
                    let mut address = vec![0; addr_len + 2];
                    stream.read_exact(&mut address).await.unwrap();
                    stream.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await.unwrap();
                    let mut headers = Vec::new();
                    while !headers.ends_with(b"\r\n\r\n") {
                        headers.push(stream.read_u8().await.unwrap());
                    }
                    assert!(String::from_utf8_lossy(&headers).starts_with(&format!("GET {path} ")));
                    let response = format!("HTTP/1.1 302 Found\r\nLocation: {redirect}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    stream.write_all(response.as_bytes()).await.unwrap();
                }
            });
            let result = search.resolve(&listen, "http://result.invalid/start", None, None, Some(&scope)).await.unwrap();
            assert!(matches!(result, ttsearch::Resolved::Magnet(url) if url == magnet));
            fake.await.unwrap();
            assert!(tokio::time::timeout(Duration::from_millis(25), local_origin.accept()).await.is_err());
            std::fs::remove_dir_all(dir).unwrap();
        }).await.unwrap();
    }

    #[tokio::test]
    async fn result_redirects_leave_the_direct_indexer_route_and_stop_at_eight() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let indexer = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let local = Search::local_client().unwrap();
            let tunnel = ttsearch::client_builder().redirect(Policy::none())
                .proxy(reqwest::Proxy::http(format!("http://{}", proxy.local_addr().unwrap())).unwrap()).build().unwrap();
            let page = url::Url::parse(&format!("http://{}/start", indexer.local_addr().unwrap())).unwrap();
            let fake = tokio::spawn(async move {
                let (mut stream, _) = request(&indexer).await;
                stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://indexer-result.invalid/file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                drop(stream);
                for _ in 0..8 {
                    let (mut stream, head) = request(&proxy).await;
                    assert!(head.starts_with("GET http://indexer-result.invalid/file "));
                    stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                }
            });
            let error = ttsearch::resolve(&tunnel, &local, Some(page.origin()), page.as_str(), is_torrent).await.err().unwrap();
            assert_eq!(error.to_string(), "Too many redirects");
            fake.await.unwrap();
        }).await.unwrap();
    }

    #[tokio::test]
    async fn result_redirect_cannot_forward_the_indexer_key() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let indexer = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let local = Search::local_client().unwrap();
            let tunnel = ttsearch::client_builder().redirect(Policy::none())
                .proxy(reqwest::Proxy::http(format!("http://{}", proxy.local_addr().unwrap())).unwrap()).build().unwrap();
            let page = url::Url::parse(&format!("http://{}/start?apikey=test-only", indexer.local_addr().unwrap())).unwrap();
            let fake = tokio::spawn(async move {
                let (mut stream, _) = request(&indexer).await;
                stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://indexer-result.invalid/file?apikey=test-only\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            });
            let error = ttsearch::resolve(&tunnel, &local, Some(page.origin()), page.as_str(), is_torrent).await.err().unwrap();
            assert_eq!(error.to_string(), "The indexer redirected its API key to another site");
            fake.await.unwrap();
        }).await.unwrap();
    }

    #[tokio::test]
    async fn oversized_search_page_without_content_length_is_refused() {
        tokio::time::timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let page = url::Url::parse(&format!("http://{}/page", listener.local_addr().unwrap())).unwrap();
            let local = Search::local_client().unwrap();
            let fake = tokio::spawn(async move {
                let (mut stream, _) = request(&listener).await;
                stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").await.unwrap();
                let block = [b'x'; 16384];
                for _ in 0..=(16 * 1024 * 1024 / block.len()) {
                    if stream.write_all(&block).await.is_err() { break; }
                }
            });
            let error = ttsearch::resolve(&local, &local, Some(page.origin()), page.as_str(), is_torrent).await.err().unwrap();
            assert_eq!(error.to_string(), "Response is too large");
            fake.await.unwrap();
        }).await.unwrap();
    }

    #[test]
    fn unreadable_preferences_block_edits_and_preserve_both_copies() {
        let dir = tmp();
        let path = dir.join("search.json");
        let backup = path.with_extension("json.bak");
        std::fs::write(&path, "broken main").unwrap();
        std::fs::write(&backup, "broken backup").unwrap();
        let s = Search::load(&dir);
        assert!(s.settings().is_err());
        assert!(s.set_options(&json!({ "safe": false })).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "broken main");
        assert_eq!(std::fs::read_to_string(backup).unwrap(), "broken backup");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_trackerless_octet_stream_torrent_can_start_with_a_comment() {
        let torrent = b"d7:comment4:test4:infod6:lengthi1e4:name1:x12:piece lengthi16384e6:pieces20:xxxxxxxxxxxxxxxxxxxxee";
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let page = url::Url::parse(&format!("http://{}/file", listener.local_addr().unwrap())).unwrap();
            let local = Search::local_client().unwrap();
            let fake = tokio::spawn(async move {
                let (mut stream, _) = request(&listener).await;
                let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n", torrent.len());
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(torrent).await.unwrap();
            });
            let resolved = ttsearch::resolve(&local, &local, Some(page.origin()), page.as_str(), is_torrent).await.unwrap();
            assert!(matches!(resolved, ttsearch::Resolved::Torrent(bytes) if bytes.as_slice() == &torrent[..]));
            fake.await.unwrap();
        }).await.unwrap();
    }

    #[test]
    fn bookmarks_round_trip() {
        let dir = tmp();
        let s = Search::load(&dir);
        let a = json!({ "name": "Debian", "magnet": "magnet:?xt=urn:btih:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "infoHash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" });
        let b = json!({ "name": "Page only", "magnet": "", "magnetPage": "https://x/1", "infoHash": "" });
        s.bookmark(a.clone(), true).unwrap();
        s.bookmark(b.clone(), true).unwrap();
        s.bookmark(a.clone(), true).unwrap(); // no duplicate
        assert_eq!(s.settings().unwrap()["bookmarks"].as_array().unwrap().len(), 2);
        let export = s.export_bookmarks().unwrap();
        s.bookmark(a, false).unwrap();
        assert_eq!(s.settings().unwrap()["bookmarks"].as_array().unwrap().len(), 1);
        assert_eq!(s.import_bookmarks(&export).unwrap(), (1, 1, 0));
        assert_eq!(s.import_bookmarks(&json!([
            { "name": "First", "magnetPage": "https://x/2?apikey=one" },
            { "name": "Duplicate", "magnetPage": "https://x/2?apikey=two" }
        ])).unwrap(), (1, 1, 0));
        assert_eq!(s.import_bookmarks(&json!([{}, { "name": "Bad", "magnet": "magnet:" }])).unwrap(), (0, 0, 2));
        assert!(s.import_bookmarks(&json!({ "x": 1 })).is_err());
        assert!(s.bookmark(json!({ "nothing": 1 }), true).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn failed_options_leave_preferences_alone() {
        let dir = tmp();
        let s = Search::load(&dir.join("missing"));
        assert!(s.set_options(&json!({ "safe": false, "doh": "nope" })).is_err());
        assert!(s.set_options(&json!({ "safe": false, "keepHistory": false })).is_err());
        assert_eq!(s.settings().unwrap()["safe"], true);
        assert_eq!(s.settings().unwrap()["keepHistory"], true);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bookmark_exports_strip_url_credentials() {
        let dir = tmp();
        let s = Search::load(&dir);
        s.bookmark(json!({
            "name": "An indexer result",
            "magnetPage": "https://user:test-password@indexer.invalid/dl?jackett_apikey=test-key&path=abc",
            "details": "https://indexer.invalid/details?apiKey=test-key&id=7",
        }), true).unwrap();
        let export = s.export_bookmarks().unwrap();
        let b = &export["bookmarks"][0];
        assert_eq!(b["magnetPage"], "https://indexer.invalid/dl?path=abc");
        assert_eq!(b["magnetPageKey"], "jackett_apikey");
        assert_eq!(b["details"], "https://indexer.invalid/details?id=7");
        assert_eq!(s.import_bookmarks(&export).unwrap(), (0, 1, 0));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn indexer_key_reuse_requires_the_same_origin() {
        assert!(same_origin("https://indexer.invalid:443/one", "https://indexer.invalid/two"));
        assert!(!same_origin("https://indexer.invalid", "http://indexer.invalid"));
        assert!(!same_origin("https://indexer.invalid", "https://indexer.invalid:9443"));
        assert!(!same_origin("https://indexer.invalid", "https://indexer.invalid@other.invalid"));
    }

    #[test]
    fn old_indexer_bookmarks_keep_their_saved_trackers() {
        let dir = tmp();
        let hash = "abcdef0123456789abcdef0123456789abcdef01";
        let generated = ttsearch::magnet_for(hash, "Test");
        let hit = json!({ "providerId": "torznab:old", "name": "Test", "infoHash": hash, "magnet": generated });
        std::fs::write(dir.join("search.json"), json!({ "bookmarks": [hit] }).to_string()).unwrap();
        let s = Search::load(&dir);
        assert_eq!(s.settings().unwrap()["bookmarks"][0]["magnet"], generated);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn history_is_newest_first_and_can_be_off() {
        let dir = tmp();
        let s = Search::load(&dir);
        s.change(false, |p| {
            p.history = vec!["b".into(), "a".into()];
            Ok(())
        }).unwrap();
        s.forget_history(Some("a")).unwrap();
        assert_eq!(s.settings().unwrap()["history"], json!(["b"]));
        let backup = dir.join("search.json.bak");
        let recovered: Prefs = serde_json::from_slice(&std::fs::read(&backup).unwrap()).unwrap();
        assert_eq!(recovered.history, vec!["b"]);
        s.set_options(&json!({ "keepHistory": false })).unwrap();
        assert_eq!(s.settings().unwrap()["history"], json!([]));
        std::fs::write(dir.join("search.json"), b"broken").unwrap();
        assert_eq!(Search::load(&dir).settings().unwrap()["history"], json!([]));
        std::fs::remove_dir_all(&dir).ok();
    }
}
