//! What a browser adds to a download: the cookies, referrer and user agent of the page that started
//! it. Kept in memory only (never written to downloads.json), so a download resumed after a restart
//! may need the page again.

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default, rename = "hostOnly")]
    pub host_only: bool,
    #[serde(default = "slash")]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
}

fn slash() -> String {
    "/".into()
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Extra {
    #[serde(default)]
    pub cookies: Vec<Cookie>,
    pub referer: Option<String>,
    #[serde(rename = "userAgent")]
    pub user_agent: Option<String>,
}

const MAX_COOKIES: usize = 500;
const MAX_TEXT: usize = 8192;

fn clean(s: &str, extra_bad: &[char]) -> bool {
    s.len() <= MAX_TEXT && !s.chars().any(|c| c.is_control() || extra_bad.contains(&c))
}

impl Extra {
    /// Drops anything that could smuggle a header (line breaks, ';' inside a cookie). None = refuse.
    pub fn checked(mut self) -> Option<Self> {
        if self.cookies.len() > MAX_COOKIES {
            return None;
        }
        self.cookies.retain(|c| clean(&c.name, &[';', '=']) && clean(&c.value, &[';']) && clean(&c.domain, &[]) && clean(&c.path, &[]));
        if let Some(r) = &self.referer {
            if !(clean(r, &[]) && (r.starts_with("http://") || r.starts_with("https://"))) {
                self.referer = None;
            }
        }
        if let Some(u) = &self.user_agent {
            if !clean(u, &[]) {
                self.user_agent = None;
            }
        }
        Some(self)
    }

    /// The Cookie header for a URL (RFC 6265 section 5.4), or None.
    pub fn cookie_header(&self, url: &url::Url) -> Option<String> {
        let host = url.host_str()?.to_lowercase();
        let path = if url.path().is_empty() { "/" } else { url.path() };
        let mut hits: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| {
                let d = c.domain.trim_start_matches('.').to_lowercase();
                let dom = if c.host_only { host == d } else { host == d || host.ends_with(&format!(".{d}")) };
                let pat = path == c.path || (path.starts_with(&c.path) && (c.path.ends_with('/') || path.as_bytes().get(c.path.len()) == Some(&b'/')));
                dom && pat && (!c.secure || url.scheme() == "https")
            })
            .collect();
        if hits.is_empty() {
            return None;
        }
        hits.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        Some(hits.iter().map(|c| if c.name.is_empty() { c.value.clone() } else { format!("{}={}", c.name, c.value) }).collect::<Vec<_>>().join("; "))
    }
}

/// Adds the browser's cookie and referrer to a request. reqwest drops the Cookie header itself when
/// a redirect leaves the host, and each later request here gets only the cookies that match it.
pub fn apply(rb: reqwest::RequestBuilder, url: &str, extra: Option<&Extra>) -> reqwest::RequestBuilder {
    let Some(x) = extra else { return rb };
    let mut rb = rb;
    if let Ok(u) = url::Url::parse(url) {
        if let Some(c) = x.cookie_header(&u) {
            rb = rb.header(reqwest::header::COOKIE, c);
        }
    }
    if let Some(r) = &x.referer {
        rb = rb.header(reqwest::header::REFERER, r);
    }
    rb
}

#[cfg(test)]
mod tests {
    use super::*;

    fn x() -> Extra {
        serde_json::from_value(serde_json::json!({
            "cookies": [
                {"name":"a","value":"1","domain":".example.com","hostOnly":false,"path":"/","secure":false},
                {"name":"s","value":"2","domain":"example.com","hostOnly":true,"path":"/dl","secure":true},
                {"name":"bad","value":"x\r\nHost: evil","domain":"example.com","hostOnly":true,"path":"/","secure":false}
            ],
            "referer": "https://example.com/page"
        }))
        .unwrap()
    }

    #[test]
    fn matches_like_a_browser() {
        let e = x().checked().unwrap();
        let u = |s: &str| url::Url::parse(s).unwrap();
        assert_eq!(e.cookie_header(&u("https://cdn.example.com/f")), Some("a=1".into()));
        assert_eq!(e.cookie_header(&u("https://example.com/dl/f.zip")), Some("s=2; a=1".into()));
        assert_eq!(e.cookie_header(&u("http://example.com/dl/f.zip")), Some("a=1".into()));
        assert_eq!(e.cookie_header(&u("https://other.org/")), None);
    }
}
