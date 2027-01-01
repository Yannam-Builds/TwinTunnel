//! Data-only provider adapters. The core verifies the catalog before dispatch.
//! There is no JavaScript, plugin loader or user-supplied request code.
use super::{Category, Hit, challenge_or, hit, magnet_for, parse_size, read_body, util};
use anyhow::{Context, Result, ensure};
use reqwest::Client;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub id: String,
    pub name: String,
    pub url: String,
    pub kind: String,
    pub group: String,
    pub row: String,
    pub title: String,
    pub size: String,
    pub seeds: String,
}
impl Site {
    pub fn key(&self) -> String {
        format!("site:{}", self.id)
    }
    pub fn category(&self) -> Category {
        Category::parse(&self.group)
    }
    pub fn origin(&self) -> Result<String> {
        Ok(Url::parse(&self.url)?.origin().ascii_serialization())
    }
    pub fn check(&self) -> Result<()> {
        ensure!(
            self.url.starts_with("https://") && Url::parse(&self.url)?.domain().is_some(),
            "Invalid provider origin"
        );
        if !self.row.is_empty() {
            for s in [&self.row, &self.title, &self.size, &self.seeds] {
                if !s.is_empty() {
                    selector(s)?;
                }
            }
        }
        Ok(())
    }
}
fn selector(s: &str) -> Result<Selector> {
    Selector::parse(s).map_err(|_| anyhow::anyhow!("Invalid search selector"))
}
fn number(s: &Value) -> Option<u64> {
    s.as_u64().or_else(|| s.as_str()?.parse().ok())
}
fn text<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| v[*k].as_str().filter(|s| !s.trim().is_empty()))
}
fn direct(name: &str, link: &str) -> Option<Hit> {
    let m = if link.starts_with("magnet:?") {
        link.to_owned()
    } else {
        if link.len() != 40 || !link.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        magnet_for(link, name)
    };
    let hash = util::hash_of(&m)?;
    if hash.bytes().all(|b| b == b'0') {
        return None;
    }
    Some(hit(name.to_owned(), m, hash))
}
fn html(site: &Site, base: &Url, body: &str) -> Result<Vec<Hit>> {
    let doc = Html::parse_document(body);
    let rows = selector(&site.row)?;
    let titles = selector(&site.title)?;
    let seeds = selector(&site.seeds).ok();
    let sizes = selector(&site.size).ok();
    let anchor = selector("a[href]")?;
    let magnet = selector("a[href^='magnet:']")?;
    let detail = selector(
        "a[href*='detail'],a[href*='/view/'],a[href*='/torrent/'],a[href*='viewtopic'],a[href*='/information/'],td.dn-btn a",
    )?;
    let mut out = Vec::new();
    for row in doc.select(&rows).take(200) {
        let Some(title) = row.select(&titles).next() else {
            continue;
        };
        let label = title.text().collect::<String>();
        let name = label.trim();
        if name.is_empty() || name.len() > 1024 {
            continue;
        }
        let page = title
            .attr("href")
            .or_else(|| title.select(&anchor).next()?.attr("href"))
            .or_else(|| row.select(&detail).next()?.attr("href"))
            .and_then(|href| base.join(href).ok())
            .filter(|u| {
                u.origin() == base.origin() && u.username().is_empty() && u.password().is_none()
            })
            .map(String::from);
        let mut h = if let Some(h) = row
            .select(&magnet)
            .find_map(|a| direct(name, a.attr("href")?))
            .or_else(|| {
                row.select(&anchor)
                    .filter_map(|a| a.attr("href"))
                    .take(20)
                    .flat_map(|u| u.split(|c: char| !c.is_ascii_hexdigit()))
                    .find_map(|s| if s.len() == 40 { direct(name, s) } else { None })
            }) {
            h
        } else if let Some(p) = &page {
            Hit::needs_fetch(name.to_owned(), p.clone())
        } else {
            continue;
        };
        h.details = page;
        h.size = sizes
            .as_ref()
            .and_then(|s| parse_size(&row.select(s).next()?.text().collect::<String>()));
        h.seeders = seeds.as_ref().and_then(|s| {
            row.select(s)
                .next()?
                .text()
                .collect::<String>()
                .trim()
                .replace(',', "")
                .parse()
                .ok()
        });
        out.push(h);
    }
    Ok(out)
}
fn parse_json(kind: &str, v: &Value) -> Vec<Hit> {
    let mut out = vec![];
    if kind == "episodes" {
        for (name, o) in v.as_object().into_iter().flatten().take(100) {
            for dl in o["downloads"].as_array().into_iter().flatten().take(6) {
                if let Some(h) = dl["magnet"].as_str().and_then(|m| {
                    direct(&format!("{name} {}", dl["res"].as_str().unwrap_or("")), m)
                }) {
                    out.push(h)
                }
            }
        }
        return out;
    }
    let list = match kind {
        "movies" => &v["data"]["movies"],
        "archive" => &v["response"]["docs"],
        "batch" => &v["data"],
        "items" => &v["items"],
        "ranked" => &v["hits"],
        "records" | "query" => &v["torrents"],
        _ => v,
    };
    for o in list.as_array().into_iter().flatten().take(150) {
        let Some(name) = text(o, &["title_long", "title", "name", "label"])
            .or_else(|| text(&o["release"]["name"], &["english", "main"]))
        else {
            continue;
        };
        let entries = if kind == "movies" {
            o["torrents"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or_default()
        } else {
            std::slice::from_ref(o)
        };
        for e in entries.iter().take(10) {
            let label = if let Some(q) = e["quality"].as_str() {
                format!("{name} {q}")
            } else {
                name.to_string()
            };
            let mut h = if let Some(h) = text(
                e,
                &[
                    "magnet",
                    "magnetUrl",
                    "info_hash",
                    "infohash",
                    "hash",
                    "btih",
                ],
            )
            .and_then(|s| direct(&label, s))
            {
                h
            } else {
                continue;
            };
            h.size = ["size_bytes", "bytes", "size", "item_size"]
                .iter()
                .find_map(|k| number(&e[*k]))
                .or_else(|| parse_size(e["size"].as_str()?));
            h.seeders = number(&e["seeders"])
                .or_else(|| number(&e["seeds"]))
                .and_then(|n| n.try_into().ok());
            h.peers = number(&e["leechers"])
                .or_else(|| number(&e["peers"]))
                .and_then(|n| n.try_into().ok());
            out.push(h);
        }
    }
    out
}

async fn read(request: reqwest::RequestBuilder) -> Result<String> {
    let res = request.send().await.map_err(|e| e.without_url())?;
    if !res.status().is_success() {
        return Err(challenge_or(res.status(), res.headers()));
    }
    let encoding = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|t| t.split("charset=").nth(1))
        .and_then(|s| encoding_rs::Encoding::for_label(s.trim().as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let bytes = read_body(res, 4 * 1024 * 1024, false).await?;
    Ok(encoding.decode(&bytes).0.into_owned())
}
pub async fn search(client: &Client, site: &Site, q: &str, safe: bool) -> Result<Vec<Hit>> {
    ensure!(q.len() <= 1024, "Search is too long");
    let encoded = util::enc(q).replace('+', if site.kind == "slug" { "-" } else { "%20" });
    let url = Url::parse(&site.url.replace("{q}", &encoded))?;
    let kind = site.kind.as_str();
    let req = match kind {
        "query" => client.post(url.clone()).json(&json!({"query":q})),
        "ranked" => client.post(url.clone()).json(&json!({
            "query": q, "size":100,"order_by":"seeders","order_direction":"desc",
            "hide_unsafe": true,"hide_xxx":safe
        })),
        "batch" => client.post(url.clone()).json(&json!([{"search":q},30,1])),
        "ajax" => client
            .post(url.clone())
            .header("X-Requested-With", "XMLHttpRequest"),
        "form" => client.post(url.clone()).form(&[
            ("nm", q),
            ("f[]", "-1"),
            ("o", "10"),
            ("s", "2"),
            ("tm", "-1"),
            ("shf", "1"),
            ("ta", "-1"),
            ("sns", "-1"),
            ("sds", "4"),
            ("submit", "Поиск"),
        ]),
        "layout" => client
            .get(url.clone())
            .header("Cookie", "layout=def_wlinks"),
        _ => client.get(url.clone()),
    };
    let body = read(req).await?;
    let mut hits = if kind == "releases" {
        let data: Value = serde_json::from_str(&body)?;
        let mut hits = Vec::new();
        for id in data
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| number(&x["id"]))
            .take(4)
        {
            let page = url.join(&format!("/api/v1/anime/torrents/release/{id}"))?;
            hits.extend(parse_json(
                kind,
                &serde_json::from_str(&read(client.get(page)).await?)?,
            ));
        }
        hits
    } else if !site.row.is_empty() {
        let html_body = if kind == "ajax" {
            serde_json::from_str::<Value>(&body)?["contenido"]
                .as_str()
                .context("Missing results")?
                .to_owned()
        } else {
            body
        };
        html(site, &url, &html_body)?
    } else {
        parse_json(kind, &serde_json::from_str(&body)?)
    };
    for h in &mut hits {
        h.category = match site.category() {
            Category::All => Category::Other,
            c => c,
        };
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn list_rows_keep_metadata_and_reject_offsite_detail_pages() {
        let s: Site = serde_json::from_value(json!({
            "name":"Test","id":"test","url":"https://example.org/search?q={q}","kind":"html",
            "row":"article","title":"a.title","size":"small","seeds":"b","group":"all"
        }))
        .unwrap();
        s.check().unwrap();
        let body = format!(
            r#"
            <article><a class="title">Sample</a><a href="magnet:?xt=urn:btih:{HASH}">Get</a><small>5 MB</small><b>32</b></article>
            <article><a class="title" href="/details/1">More</a></article>
            <article><a class="title" href="//other.invalid/x">Other</a></article>
            <article><a class="title" href="file:///ignored">Bad</a></article>"#
        );
        let rows = html(&s, &Url::parse(&s.url).unwrap(), &body).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].seeders, Some(32));
        assert_eq!(rows[0].info_hash, HASH);
        assert_eq!(
            rows[1].magnet_page.as_deref(),
            Some("https://example.org/details/1")
        );
    }

    #[test]
    fn json_layouts_extract_hashes_and_skip_bad_rows() {
        let magnet = format!("magnet:?xt=urn:btih:{HASH}");
        let record = json!({"name":"Example","info_hash":HASH,"size":"512","seeders":"10"});
        for (kind, body) in [
            ("items", json!({"items":[record]})),
            (
                "ranked",
                json!({"hits":[{"title":"Test","magnetUrl":magnet}]}),
            ),
            ("records", json!({"torrents":[record]})),
            (
                "query",
                json!({"torrents":[{"title":"Sample","magnet":magnet}]}),
            ),
            (
                "movies",
                json!({"data":{"movies":[{"title_long":"Sample","torrents":[{"hash":HASH,"quality":"720p"}]}]}}),
            ),
            (
                "archive",
                json!({"response":{"docs":[{"title":"File","btih":HASH}]}}),
            ),
            (
                "hashes",
                json!([record,{"name":"unusable","info_hash":"bad"}]),
            ),
            ("batch", json!({"data":[record]})),
            (
                "episodes",
                json!({"Example":{"downloads":[{"magnet":magnet}]}}),
            ),
            ("releases", json!([{"label":"Test","hash":HASH}])),
        ] {
            let hits = parse_json(kind, &body);
            assert_eq!(hits.len(), 1, "{kind}");
            assert_eq!(hits[0].info_hash, HASH);
        }
    }
}
