//! Your own indexers through the Torznab API (Jackett, Prowlarr and other *arr services).

use anyhow::{Result, anyhow, bail};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};

use crate::util::{enc, hash_of};
use crate::{Category, Hit, hit};
use Category::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Indexer {
    pub id: String,
    pub name: String,
    /// e.g. http://192.168.1.10:9117/api/v2.0/indexers/all/results/torznab
    pub url: String,
    pub api_key: String,
    #[serde(default)]
    pub categories: Vec<Category>,
    #[serde(default = "yes")]
    pub on: bool,
}

fn yes() -> bool {
    true
}

/// The API address, with "/api" added when it's missing (as Torznab clients do).
pub fn api_url(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    if u.ends_with("api") { u.to_string() } else { format!("{u}/api") }
}

/// Whether an indexer lives on this machine or the local network: those are reached directly,
/// since a VPN tunnel can't reach them.
pub fn is_local(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url.trim()) else { return false };
    match u.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
        Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".local") || d.ends_with(".lan") || d.ends_with(".home.arpa") || !d.contains('.'),
        None => false,
    }
}

fn cat_ids(cat: Category) -> Option<&'static str> {
    Some(match cat {
        Anime => "5070",
        Apps => "4000,4010,4020,4030,4040,4050,4060,4070",
        Books => "7000,7010,7020,7030,7040,7050,7060",
        Games => "1000,4050",
        Movies => "2000,2010,2020,2030,2040,2045,2050,2060,2070,2080",
        Music => "3000,3010,3040,3050,3060",
        Porn => "6000,6010,6020,6030,6040,6045,6050,6060,6070,6080,6090",
        Series => "5000,5010,5020,5030,5040,5045,5050,5060,5080",
        Other => "8000,8010,8020",
        All => return None,
    })
}

pub fn cat_of(id: u32) -> Category {
    match id {
        1000..=1999 => Games,
        2000..=2999 => Movies,
        3030 => Books,
        3000..=3999 => Music,
        4050 => Games,
        4000..=4999 => Apps,
        5070 => Anime,
        5000..=5999 => Series,
        6000..=6999 => Porn,
        7000..=7999 => Books,
        _ => Other,
    }
}

fn local_origin(url: &str) -> Option<url::Origin> {
    is_local(url).then(|| url::Url::parse(url.trim()).ok()).flatten().map(|u| u.origin())
}

pub async fn search(tunnel: &reqwest::Client, local: &reqwest::Client, ix: &Indexer, q: &str, cat: Category) -> Result<Vec<Hit>> {
    let mut url = format!("{}?apikey={}&extended=1&t=search&q={}", api_url(&ix.url), enc(&ix.api_key), enc(q));
    if cat != All && (ix.categories.is_empty() || ix.categories.contains(&cat)) {
        if let Some(ids) = cat_ids(cat) {
            url.push_str(&format!("&cat={ids}"));
        }
    }
    let res = crate::get_redirects(tunnel, local, local_origin(&ix.url), &url, false).await?;
    let status = res.status();
    if status.as_u16() == 401 {
        bail!("the API key was refused");
    }
    if !status.is_success() {
        bail!("answered {status}");
    }
    parse_results(&crate::read_text(res).await?)
}

/// Checks the address and key, and returns the categories the indexer has.
pub async fn check(tunnel: &reqwest::Client, local: &reqwest::Client, url: &str, key: &str) -> Result<Vec<Category>> {
    let res = crate::get_redirects(tunnel, local, local_origin(url), &format!("{}?t=caps&apikey={}", api_url(url), enc(key)), false).await?;
    if res.status().as_u16() == 401 {
        bail!("The API key was refused");
    }
    if !res.status().is_success() {
        bail!("It answered {}", res.status());
    }
    parse_caps(&crate::read_text(res).await?)
}

fn attr(e: &BytesStart, name: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.as_ref() == name).and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok()).map(|v| v.to_string())
}

/// Jackett answers 200 with <error code=".." description=".."/> on a bad key or request.
fn error_of(e: &BytesStart) -> Option<anyhow::Error> {
    (e.name().as_ref() == b"error").then(|| {
        match attr(e, b"code").and_then(|code| code.parse::<u32>().ok()) {
            Some(100) => anyhow!("the API key was refused"),
            Some(code) => anyhow!("the indexer reported error {code}"),
            None => anyhow!("the indexer reported an error"),
        }
    })
}

pub fn parse_caps(xml: &str) -> Result<Vec<Category>> {
    let mut r = Reader::from_str(xml);
    let mut cats = Vec::new();
    let mut saw_caps = false;
    loop {
        match r.read_event()? {
            Event::Start(e) | Event::Empty(e) => {
                if let Some(err) = error_of(&e) {
                    return Err(err);
                }
                match e.name().as_ref() {
                    b"caps" => saw_caps = true,
                    b"category" | b"subcat" => {
                        if let Some(id) = attr(&e, b"id").and_then(|i| i.parse::<u32>().ok()).filter(|i| *i < 100000) {
                            let c = cat_of(id);
                            if !cats.contains(&c) {
                                cats.push(c);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !saw_caps {
        bail!("That address doesn't look like a Torznab API");
    }
    Ok(cats)
}

#[derive(Default)]
struct Item {
    title: String,
    guid: String,
    link: String,
    comments: String,
    size: Option<u64>,
    pub_date: String,
    enclosure: Option<String>,
    magnet: Option<String>,
    infohash: Option<String>,
    seeders: Option<u32>,
    peers: Option<u32>,
    cats: Vec<u32>,
}

pub fn parse_results(xml: &str) -> Result<Vec<Hit>> {
    let mut r = Reader::from_str(xml);
    let mut text = String::new();
    let mut out = Vec::new();
    let mut item: Option<Item> = None;
    let mut field: Vec<u8> = Vec::new();
    loop {
        match r.read_event()? {
            Event::Start(e) => {
                text.clear();
                if let Some(err) = error_of(&e) {
                    return Err(err);
                }
                if e.name().as_ref() == b"item" {
                    item = Some(Item::default());
                } else {
                    field = e.name().as_ref().to_vec();
                }
                if let Some(it) = item.as_mut() {
                    on_tag(it, &e);
                }
            }
            Event::Empty(e) => {
                if let Some(err) = error_of(&e) {
                    return Err(err);
                }
                if let Some(it) = item.as_mut() {
                    on_tag(it, &e);
                }
            }
            Event::Text(t) if item.is_some() => text.push_str(&t.decode()?),
            Event::CData(t) if item.is_some() => text.push_str(&t.decode()?),
            Event::GeneralRef(t) if item.is_some() => {
                if let Some(c) = t.resolve_char_ref()? {
                    text.push(c);
                } else if let Some(v) = quick_xml::escape::resolve_xml_entity(&t.decode()?) {
                    text.push_str(v);
                } else {
                    bail!("unexpected XML entity");
                }
            }
            Event::End(e) => {
                if field == e.name().as_ref() && !text.is_empty() {
                    if let Some(it) = item.as_mut() {
                        on_text(it, &field, text.trim().to_owned());
                    }
                }
                text.clear();
                if e.name().as_ref() == b"item" {
                    if let Some(h) = item.take().and_then(to_hit) {
                        out.push(h);
                    }
                }
                field.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

fn on_tag(it: &mut Item, e: &BytesStart) {
    let name = e.name();
    let n = name.as_ref();
    if n == b"enclosure" {
        it.enclosure = attr(e, b"url");
    } else if n.ends_with(b":attr") || n == b"attr" {
        let (Some(k), Some(v)) = (attr(e, b"name"), attr(e, b"value")) else { return };
        match k.as_str() {
            "seeders" => it.seeders = v.parse().ok(),
            "peers" => it.peers = v.parse().ok(),
            "infohash" => it.infohash = Some(v),
            "magneturl" => it.magnet = Some(v),
            "size" => it.size = it.size.or(v.parse().ok()),
            "category" => {
                if let Ok(c) = v.parse() {
                    it.cats.push(c)
                }
            }
            _ => {}
        }
    }
}

fn on_text(it: &mut Item, field: &[u8], v: String) {
    match field {
        b"title" => it.title = v,
        b"guid" => it.guid = v,
        b"link" => it.link = v,
        b"comments" => it.comments = v,
        b"size" => it.size = v.trim().parse().ok(),
        b"category" => it.cats.extend(v.trim().parse::<u32>().ok()),
        b"pubDate" => it.pub_date = v,
        _ => {}
    }
}

fn to_hit(it: Item) -> Option<Hit> {
    if it.title.is_empty() {
        return None;
    }
    let magnet = it.magnet.iter().chain(it.enclosure.iter()).chain(std::iter::once(&it.link))
        .filter(|m| m.starts_with("magnet:"))
        .find_map(|m| hash_of(m).map(|ih| (m.clone(), ih)));
    let hash = it.infohash.as_ref().and_then(|h| hash_of(&format!("magnet:?xt=urn:btih:{}", h.trim())));
    let mut h = if let Some(link) = it.enclosure.iter().chain(std::iter::once(&it.link))
        .find(|l| l.starts_with("http://") || l.starts_with("https://"))
    {
        let mut h = Hit::needs_fetch(it.title, link.clone());
        h.info_hash = hash.or_else(|| magnet.map(|(_, hash)| hash)).unwrap_or_default();
        h
    } else if let Some((magnet, hash)) = magnet {
        hit(it.title, magnet, hash)
    } else {
        let hash = hash?;
        let magnet = format!("magnet:?xt=urn:btih:{hash}&dn={}", enc(&it.title));
        let mut h = hit(it.title, magnet, hash);
        h.warning = Some("This result has no trackers, so it may not find peers");
        h
    };
    h.size = it.size;
    h.seeders = it.seeders;
    h.peers = it.peers;
    h.uploaded = chrono::DateTime::parse_from_rfc2822(it.pub_date.trim()).ok().map(|d| d.timestamp());
    h.details = Some(it.comments.clone()).filter(|c| c.starts_with("http")).or_else(|| Some(it.guid.clone()).filter(|g| g.starts_with("http")));
    // the standard ids say more than custom ones (100000 and up)
    h.category = it.cats.iter().copied().filter(|c| *c < 100000)
        .min_by_key(|&c| (cat_of(c) != Porn, c)).map(cat_of).unwrap_or(Other);
    Some(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const JACKETT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom" xmlns:torznab="http://torznab.com/schemas/2015/feed">
  <channel>
    <item>
      <title>Debian 12.5 netinst</title>
      <guid>https://example.org/t/1</guid>
      <comments>https://example.org/t/1</comments>
      <pubDate>Mon, 01 Jan 2024 00:00:00 +0000</pubDate>
      <size>658505728</size>
      <link>http://127.0.0.1:9117/dl/x/?jackett_apikey=k&amp;path=abc</link>
      <category>4000</category>
      <enclosure url="http://127.0.0.1:9117/dl/x/?jackett_apikey=k&amp;path=abc" length="658505728" type="application/x-bittorrent" />
      <torznab:attr name="category" value="4000" />
      <torznab:attr name="category" value="100023" />
      <torznab:attr name="seeders" value="42" />
      <torznab:attr name="peers" value="50" />
      <torznab:attr name="infohash" value="ABCDEF0123456789ABCDEF0123456789ABCDEF01" />
    </item>
    <item>
      <title><![CDATA[Only a torrent link]]></title>
      <guid>2</guid>
      <link>http://127.0.0.1:9117/dl/y/</link>
      <torznab:attr name="seeders" value="3" />
    </item>
  </channel>
</rss>"#;

    #[test]
    fn split_entities_preserve_spaces() {
        let xml = JACKETT.replace("Debian 12.5 netinst", "One &amp; Two &#33;");
        assert_eq!(parse_results(&xml).unwrap()[0].name, "One & Two !");
    }

    #[test]
    fn results() {
        let h = parse_results(JACKETT).unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].name, "Debian 12.5 netinst");
        assert_eq!(h[0].info_hash, "abcdef0123456789abcdef0123456789abcdef01");
        assert!(h[0].magnet.is_empty());
        assert_eq!(h[0].magnet_page.as_deref(), Some("http://127.0.0.1:9117/dl/x/?jackett_apikey=k&path=abc"));
        assert_eq!((h[0].seeders, h[0].peers, h[0].size), (Some(42), Some(50), Some(658505728)));
        assert_eq!(h[0].category, Apps);
        assert_eq!(h[0].uploaded, Some(1704067200));
        assert_eq!(h[0].details.as_deref(), Some("https://example.org/t/1"));
        assert_eq!(h[1].name, "Only a torrent link");
        assert!(h[1].magnet.is_empty());
        assert_eq!(h[1].magnet_page.as_deref(), Some("http://127.0.0.1:9117/dl/y/"));
    }

    #[test]
    fn indexer_download_link_wins_and_bare_hash_warns() {
        let hash = "abcdef0123456789abcdef0123456789abcdef01";
        let supplied = format!("magnet:?xt=urn:btih:{hash}&tr=https%3A%2F%2Ftracker.invalid");
        let h = to_hit(Item { title: "Test".into(), link: supplied.clone(), enclosure: Some("https://indexer.invalid/file".into()), infohash: Some(hash.into()), ..Default::default() }).unwrap();
        assert!(h.magnet.is_empty());
        assert_eq!(h.magnet_page.as_deref(), Some("https://indexer.invalid/file"));
        assert!(h.warning.is_none());
        let h = to_hit(Item { title: "Test".into(), link: supplied.clone(), ..Default::default() }).unwrap();
        assert_eq!(h.magnet, supplied);
        assert!(h.warning.is_none());
        let h = to_hit(Item { title: "Test".into(), infohash: Some(hash.into()), ..Default::default() }).unwrap();
        assert_eq!(h.magnet, format!("magnet:?xt=urn:btih:{hash}&dn=Test"));
        assert_eq!(h.warning, Some("This result has no trackers, so it may not find peers"));
    }

    #[test]
    fn adult_categories_take_precedence_in_both_formats() {
        let h = parse_results(&JACKETT.replace("<category>4000</category>", "<category>6000</category>")).unwrap();
        assert_eq!(h[0].category, Porn);
        let h = parse_results(&JACKETT.replace("value=\"100023\"", "value=\"6000\"")).unwrap();
        assert_eq!(h[0].category, Porn);
    }

    #[test]
    fn errors_and_caps() {
        let e = parse_results(r#"<?xml version="1.0"?><error code="100" description="Invalid API Key" />"#).unwrap_err();
        assert!(e.to_string().contains("API key"));
        let e = parse_results(r#"<?xml version="1.0"?><error code="101" description="echoed request credentials" />"#).unwrap_err();
        assert_eq!(e.to_string(), "the indexer reported error 101");
        let caps = parse_caps(r#"<caps><categories><category id="2000" name="Movies"><subcat id="2040"/></category><category id="5070" name="Anime"/><category id="100001" name="x"/></categories></caps>"#).unwrap();
        assert_eq!(caps, vec![Movies, Anime]);
        assert!(parse_caps("<html></html>").is_err());
    }

    #[test]
    fn addresses() {
        assert_eq!(api_url("http://h:9696/1/"), "http://h:9696/1/api");
        assert_eq!(api_url("http://h/api"), "http://h/api");
        assert!(is_local("http://192.168.1.5:9117/x"));
        assert!(is_local("http://localhost:9696"));
        assert!(is_local("http://nas:9117"));
        assert!(!is_local("https://indexer.example.com/api"));
    }
}
