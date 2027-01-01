//! Torrent search through configured indexers.
//!
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use url::{Origin, Url};

pub mod catalog;
pub mod doh;
pub mod torznab;
mod util;

pub use util::{magnet_for, parse_size};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    All,
    Movies,
    Series,
    Anime,
    Music,
    Apps,
    Games,
    Books,
    Porn,
    Other,
}

impl Category {
    pub fn parse(s: &str) -> Category {
        match s.to_ascii_lowercase().as_str() {
            "movies" => Category::Movies,
            "series" | "tv" => Category::Series,
            "anime" => Category::Anime,
            "music" => Category::Music,
            "apps" => Category::Apps,
            "games" => Category::Games,
            "books" => Category::Books,
            "porn" | "adult" => Category::Porn,
            "other" => Category::Other,
            _ => Category::All,
        }
    }
}

/// What the UI shows about a provider.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub categories: &'static [Category],
    /// Turned on until the user changes the list.
    pub default_on: bool,
    /// Short warning shown next to the switch, if any.
    pub note: Option<&'static str>,
    pub nsfw: bool,
    pub cloudflare: bool,
}

/// One search result.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub provider: String,
    pub provider_id: String,
    pub name: String,
    /// Empty when the magnet has to be fetched from `magnet_page` first.
    pub magnet: String,
    /// Where the magnet (or .torrent) is, for sites that don't list it with the results.
    pub magnet_page: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub magnet_page_key: Option<String>,
    /// Lower-case hex info-hash; empty while unknown.
    pub info_hash: String,
    pub size: Option<u64>,
    pub seeders: Option<u32>,
    pub peers: Option<u32>,
    /// Unix seconds.
    pub uploaded: Option<i64>,
    pub category: Category,
    pub details: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<&'static str>,
}

pub(crate) fn hit(name: String, magnet: String, info_hash: String) -> Hit {
    Hit {
        provider: String::new(),
        provider_id: String::new(),
        name,
        magnet,
        magnet_page: None,
        magnet_page_key: None,
        info_hash,
        size: None,
        seeders: None,
        peers: None,
        uploaded: None,
        category: Category::Other,
        details: None,
        warning: None,
    }
}

impl Hit {
    pub(crate) fn needs_fetch(name: String, page: String) -> Hit {
        let mut h = hit(name, String::new(), String::new());
        h.magnet_page = Some(page);
        h
    }

    /// The key two rows are the same torrent by.
    fn key(&self) -> String {
        if !self.info_hash.is_empty() { self.info_hash.clone() } else { self.magnet_page.clone().unwrap_or_else(|| self.name.clone()) }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderError {
    pub provider: String,
    pub message: String,
    /// It answered with Cloudflare's browser check.
    pub challenged: bool,
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub hits: Vec<Hit>,
    pub errors: Vec<ProviderError>,
    /// Providers that were asked.
    pub asked: Vec<String>,
}

pub fn providers() -> Vec<ProviderInfo> {
    Vec::new()
}

/// Provider ids that are on when the user hasn't chosen any.
pub fn default_providers() -> Vec<String> {
    Vec::new()
}

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

/// A client with the browser-like headers the providers expect.
pub fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().user_agent(USER_AGENT).connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(20))
}

pub const MAX_SEARCH_BODY: usize = 16 * 1024 * 1024;
const MAX_TORRENT_BODY: usize = 32 * 1024 * 1024;
const MAX_REDIRECTS: usize = 8;
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(20);

/// What to ask, besides the query.
pub struct Plan<'a> {
    pub category: Category,
    /// Built-in provider ids that are on.
    pub catalog: &'a [catalog::Site],
    pub enabled: &'a [String],
    /// Safe mode: adult providers and adult results are left out.
    pub safe: bool,
    pub indexers: &'a [torznab::Indexer],
    /// Client for indexers on this machine or the local network (no tunnel reaches those).
    pub local: &'a reqwest::Client,
    /// Tunnel client with automatic redirects disabled.
    pub indexer_tunnel: &'a reqwest::Client,
    pub per_provider: Duration,
}

/// Asks every enabled provider that covers the category, all at once. A provider that fails
/// or takes longer than `per_provider` only adds an entry to `errors`.
pub async fn search(client: &reqwest::Client, query: &str, plan: &Plan<'_>) -> Outcome {
    let query = query.trim();
    let mut out = Outcome::default();
    if query.is_empty() {
        return out;
    }
    let cat = plan.category;
    if plan.safe && cat == Category::Porn {
        return out;
    }
    let indexers: Vec<_> = plan.indexers.iter().filter(|i| i.on && (cat == Category::All || i.categories.is_empty() || i.categories.contains(&cat))).collect();
    let _ = client;
    out.asked = indexers.iter().map(|i| i.name.clone()).collect();
    let own = indexers.iter().map(|ix| async move {
        let r = tokio::time::timeout(plan.per_provider, torznab::search(plan.indexer_tunnel, plan.local, ix, query, cat)).await.unwrap_or_else(|_| Err(anyhow!("timed out")));
        (ix.name.clone(), format!("torznab:{}", ix.id), r)
    });
    use futures_util::{stream, StreamExt};
    let sites = plan.catalog.iter().filter(|s| plan.enabled.contains(&s.key())
        && !(plan.safe && s.category() == Category::Porn)
        && (cat == Category::All || cat == s.category() || s.category() == Category::All && cat != Category::Porn));
    let jobs: Vec<_> = sites.map(|site| async move {
        let r = tokio::time::timeout(plan.per_provider, catalog::search(plan.indexer_tunnel, site, query, plan.safe))
            .await.unwrap_or_else(|_| Err(anyhow!("timed out")));
        (site.name.clone(), site.key(), r)
    }).collect();
    let (mut b, extra) = tokio::join!(join_all(own), stream::iter(jobs).buffer_unordered(4).collect::<Vec<_>>());
    out.asked.extend(extra.iter().map(|(name,_,_)| name.clone()));
    b.extend(extra);
    let mut all = Vec::new();
    for (name, id, r) in b {
        match r {
            Ok(hits) => all.extend(hits.into_iter().map(|mut h| {
                h.provider = name.clone();
                h.provider_id = id.clone();
                h
            })),
            Err(err) => {
                let message = short_error(&err);
                let challenged = message.contains("Cloudflare");
                out.errors.push(ProviderError { provider: name, message, challenged });
            }
        }
    }
    if plan.safe {
        all.retain(|h| h.category != Category::Porn);
    }
    out.hits = merge(all);
    out
}

/// Same torrent from several providers: keep one row, with the highest seeder count.
fn merge(mut hits: Vec<Hit>) -> Vec<Hit> {
    hits.retain(|h| !h.name.is_empty() && (!h.magnet.is_empty() || h.magnet_page.is_some()));
    hits.sort_by(|a, b| b.seeders.unwrap_or(0).cmp(&a.seeders.unwrap_or(0)));
    let mut seen = std::collections::HashSet::new();
    hits.retain(|h| seen.insert(h.key()));
    hits.truncate(500);
    hits
}

fn short_error(err: &anyhow::Error) -> String {
    let mut msg = err.to_string();
    for src in err.chain().skip(1) {
        let s = src.to_string();
        if !msg.contains(&s) {
            msg = format!("{msg}: {s}");
        }
    }
    if msg.chars().count() > 160 {
        msg = msg.chars().take(160).collect::<String>() + "…";
    }
    msg
}

/// What picking a result needs: a magnet, or the .torrent file itself.
pub enum Resolved {
    Magnet(String),
    Torrent(Vec<u8>),
}

async fn get_redirects(
    tunnel: &reqwest::Client, local: &reqwest::Client, local_origin: Option<Origin>, page: &str, magnet: bool,
) -> Result<reqwest::Response> {
    let mut url = Url::parse(page).context("Invalid address")?;
    let origin = url.origin();
    let keys: Vec<_> = url.query_pairs()
        .filter(|(k, v)| !v.is_empty() && ["apikey", "jackett_apikey", "api_key"].iter().any(|key| k.eq_ignore_ascii_case(key)))
        .map(|(_, v)| v.into_owned()).collect();
    for hop in 0..=MAX_REDIRECTS {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(anyhow!("Invalid redirect address"));
        }
        let client = if local_origin.as_ref().is_some_and(|origin| *origin == url.origin()) { local } else { tunnel };
        let res = client.get(url.clone()).send().await.map_err(|e| anyhow!("couldn't reach it: {}", e.without_url()))?;
        if !res.status().is_redirection() {
            return Ok(res);
        }
        let Some(loc) = location(&res) else { return Ok(res) };
        if hop == MAX_REDIRECTS {
            return Err(anyhow!("Too many redirects"));
        }
        if magnet && loc.starts_with("magnet:") {
            return Ok(res);
        }
        let next = url.join(loc).context("Invalid redirect address")?;
        if next.origin() != origin && next.query_pairs().any(|(_, v)| keys.iter().any(|key| v == key.as_str())) {
            return Err(anyhow!("The indexer redirected its API key to another site"));
        }
        url = next;
    }
    unreachable!()
}

fn location(res: &reqwest::Response) -> Option<&str> {
    res.headers().get(reqwest::header::LOCATION)?.to_str().ok()
}

fn looks_bencoded(bytes: &[u8]) -> bool {
    matches!(bytes, [b'd', b'0'..=b'9', ..])
}

/// Gets the magnet for a result whose site only links to a page (or a .torrent).
pub async fn resolve(
    tunnel: &reqwest::Client, local: &reqwest::Client, local_origin: Option<Origin>, page: &str,
    is_torrent: fn(&[u8]) -> bool,
) -> Result<Resolved> {
    tokio::time::timeout(REQUEST_DEADLINE, async {
        let res = get_redirects(tunnel, local, local_origin, page, true).await?;
        if res.status().is_redirection() {
            if let Some(loc) = location(&res).filter(|l| l.starts_with("magnet:")) {
                return Ok(Resolved::Magnet(loc.to_string()));
            }
        }
        if !res.status().is_success() {
            return Err(challenge_or(res.status(), res.headers()));
        }
        let torrent = res.headers().get(reqwest::header::CONTENT_TYPE).and_then(|c| c.to_str().ok()).is_some_and(|c| c.contains("bittorrent"));
        let bytes = read_body(res, if torrent { MAX_TORRENT_BODY } else { MAX_SEARCH_BODY }, !torrent).await?;
        if torrent || (looks_bencoded(&bytes) && is_torrent(&bytes)) {
            return Ok(Resolved::Torrent(bytes));
        }
        if bytes.len() > MAX_SEARCH_BODY {
            return Err(anyhow!("Response is too large"));
        }
        find_magnet(&String::from_utf8_lossy(&bytes)).map(Resolved::Magnet).context("the page has no magnet link")
    }).await.context("Search timed out")?
}

/// The first magnet on a page: in a link, a data attribute or an input, plain or base64-encoded.
pub fn find_magnet(html: &str) -> Option<String> {
    let unescape = |s: &str| s.replace("&amp;", "&").replace("&#x3D;", "=").replace("&#61;", "=");
    if let Some(i) = html.find("magnet:?xt=urn:btih:") {
        let rest = &html[i..];
        let end = rest.find(|c: char| c == '"' || c == '\'' || c == '<' || c == '>' || c.is_whitespace()).unwrap_or(rest.len());
        return Some(unescape(&rest[..end]));
    }
    // BlueRoms and others: data-link="<base64 of the magnet>"
    let b64 = base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    for attr in ["data-link=\"", "data-magnet=\"", "data-url=\""] {
        let mut from = 0;
        while let Some(i) = html[from..].find(attr) {
            let start = from + i + attr.len();
            let Some(len) = html[start..].find('"') else { break };
            if let Ok(d) = b64.decode(html[start..start + len].trim()) {
                if let Ok(s) = String::from_utf8(d) {
                    if s.starts_with("magnet:") {
                        return Some(s);
                    }
                }
            }
            from = start + len;
        }
    }
    None
}

fn challenge_or(status: reqwest::StatusCode, headers: &reqwest::header::HeaderMap) -> anyhow::Error {
    let cf = headers.get("cf-mitigated").is_some() || headers.get("server").and_then(|s| s.to_str().ok()).is_some_and(|s| s.contains("cloudflare"));
    if cf && (status.as_u16() == 403 || status.as_u16() == 503) {
        anyhow!("blocked by Cloudflare's browser check")
    } else {
        anyhow!("answered {status}")
    }
}

pub(crate) async fn read_body(mut res: reqwest::Response, mut limit: usize, sniff_torrent: bool) -> Result<Vec<u8>> {
    let max = if sniff_torrent { MAX_TORRENT_BODY } else { limit };
    if res.content_length().is_some_and(|n| n > max as u64) {
        return Err(anyhow!("Response is too large"));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| e.without_url())? {
        if sniff_torrent && bytes.len() < 2 {
            let mut prefix = [0; 2];
            prefix[..bytes.len()].copy_from_slice(&bytes);
            let n = chunk.len().min(prefix.len() - bytes.len());
            prefix[bytes.len()..bytes.len() + n].copy_from_slice(&chunk[..n]);
            if looks_bencoded(&prefix) {
                limit = MAX_TORRENT_BODY;
            }
        }
        if chunk.len() > limit - bytes.len() {
            return Err(anyhow!("Response is too large"));
        }
        let needed = bytes.len() + chunk.len();
        if needed > bytes.capacity() {
            let capacity = needed.max(bytes.capacity().saturating_mul(2).min(limit));
            bytes.try_reserve_exact(capacity - bytes.len()).context("Couldn't buffer the response")?;
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn read_text(res: reqwest::Response) -> Result<String> {
    let encoding = res.headers().get(reqwest::header::CONTENT_TYPE).and_then(|c| c.to_str().ok())
        .and_then(|c| c.split(';').skip(1).find_map(|p| {
            let (k, v) = p.trim().split_once('=')?;
            k.trim().eq_ignore_ascii_case("charset").then(|| v.trim().trim_matches('"'))
        }))
        .and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let bytes = read_body(res, MAX_SEARCH_BODY, false).await?;
    Ok(encoding.decode(&bytes).0.into_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn magnets_on_pages() {
        let m = super::find_magnet(r#"<a href="magnet:?xt=urn:btih:ABC&amp;dn=x">M</a>"#).unwrap();
        assert_eq!(m, "magnet:?xt=urn:btih:ABC&dn=x");
        use base64::Engine as _;
        let enc = base64::engine::general_purpose::STANDARD.encode("magnet:?xt=urn:btih:DEF");
        assert_eq!(super::find_magnet(&format!(r#"<button id="magnet-button" data-link="{enc}">"#)).unwrap(), "magnet:?xt=urn:btih:DEF");
        assert!(super::find_magnet("<p>nothing</p>").is_none());
    }
}
