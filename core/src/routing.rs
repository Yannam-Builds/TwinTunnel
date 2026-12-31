//! Route choices beyond balancing:
//!
//! - **App profiles**: extra local SOCKS5 doors (127.0.0.1:<port>), each with its own route. Point
//!   an app at a profile's port and its connections follow that route, whatever else is going on.
//!   (On a PC, a program can also be routed without any proxy setting: see apps/.)
//! - **Site rules**: a domain (and its subdomains) goes through one network, or always leaves through
//!   the same network once it has picked one ("same exit", for sites that tie a login to an address).
//!   Rules need the name the app asked for: connections that arrive as bare IP addresses (Whole PC
//!   mode resolves names first) only match rules written for that exact address.
//!
//! Quotas, the no-leak rule and pauses always win: a rule can only choose among networks that may
//! carry traffic, and a rule that requires a network fails instead of quietly using another.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;

type Exit = OnceCell<Mutex<Arc<str>>>;

/// Where a profile or rule sends traffic.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Route {
    /// balanced, like the main proxy
    Auto,
    /// this network; `fallback` = use the others while it can't carry traffic
    Link { id: String, #[serde(default)] fallback: bool },
    /// whichever network first carried it, for as long as that network can (rules only)
    Same,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub port: u16,
    pub route: Route,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Rule {
    pub id: String,
    /// "example.com" matches example.com and every name ending in ".example.com"; an IP address
    /// matches only itself.
    pub host: String,
    pub route: Route,
}

pub const MAX_PROFILES: usize = 8;
pub const MAX_RULES: usize = 200;

/// Lowercase, no trailing dot, no brackets; None if it isn't a plausible host name or address.
pub fn normalize(host: &str) -> Option<String> {
    let h = host.trim().trim_matches(['[', ']']).trim_end_matches('.').to_ascii_lowercase();
    let h = h.strip_prefix("*.").unwrap_or(&h).to_string();
    if h.is_empty() || h.len() > 253 {
        return None;
    }
    if let Ok(ip) = h.parse::<std::net::IpAddr>() {
        return Some(ip.to_string());
    }
    let ok = h.split('.').all(|l| !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    ok.then_some(h)
}

/// Whether `host` is `pattern` or under it, on a label boundary ("notexample.com" isn't under
/// "example.com"). IP addresses only match themselves.
pub fn matches(pattern: &str, host: &str) -> bool {
    if host == pattern {
        return true;
    }
    let host_ip = host.parse::<std::net::IpAddr>().ok();
    let pattern_ip = pattern.parse::<std::net::IpAddr>().ok();
    if host_ip.is_some() || pattern_ip.is_some() {
        return host_ip == pattern_ip;
    }
    host.len() > pattern.len() && host.ends_with(pattern) && host.as_bytes()[host.len() - pattern.len() - 1] == b'.'
}

/// The rule for a host: the most specific one that matches.
pub fn rule_for<'a>(rules: &'a [Rule], host: &str) -> Option<&'a Rule> {
    let h = normalize(host)?;
    rules.iter().filter(|r| matches(&r.host, &h)).max_by_key(|r| r.host.len())
}

/// The pin for an HTTP hop; an unpinned redirect keeps the original site's pin.
pub(crate) fn site_pin(rules: &[Rule], host: &str, origin: Option<&str>) -> Option<(String, bool)> {
    let pin = |host| match rule_for(rules, host).map(|r| &r.route) {
        Some(Route::Link { id, fallback }) => Some((id.clone(), *fallback)),
        _ => None,
    };
    pin(host).or_else(|| origin.and_then(pin))
}

/// Same-exit memory: rule id -> network id, forgotten after 30 idle minutes; at most 256 kept.
#[derive(Default)]
pub struct Affinity(Mutex<HashMap<String, (Arc<Exit>, Instant)>>);

const AFFINITY_TTL: Duration = Duration::from_secs(30 * 60);
const AFFINITY_MAX: usize = 256;

impl Affinity {
    pub(crate) fn slot(&self, key: &str) -> Arc<Exit> {
        let mut m = self.0.lock().unwrap();
        if let Some((link, at)) = m.get_mut(key) {
            if at.elapsed() < AFFINITY_TTL || Arc::strong_count(link) > 1 {
                *at = Instant::now();
                return link.clone();
            }
        }
        if m.len() >= AFFINITY_MAX && !m.contains_key(key) {
            m.retain(|_, (link, at)| at.elapsed() < AFFINITY_TTL || Arc::strong_count(link) > 1);
            if m.len() >= AFFINITY_MAX {
                if let Some(oldest) = m.iter().filter(|(_, (link, _))| Arc::strong_count(link) == 1)
                    .min_by_key(|(_, (_, at))| *at).map(|(k, _)| k.clone()) {
                    m.remove(&oldest);
                }
            }
        }
        let link = Arc::new(OnceCell::new());
        m.insert(key.to_string(), (link.clone(), Instant::now()));
        link
    }

    pub fn forget_rule(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(host: &str, id: &str) -> Rule {
        Rule { id: id.into(), host: normalize(host).unwrap(), route: Route::Auto }
    }

    #[test]
    fn host_matching() {
        assert_eq!(normalize("WWW.Example.COM."), Some("www.example.com".into()));
        assert_eq!(normalize("*.example.com"), Some("example.com".into()));
        assert_eq!(normalize("[0:0:0:0:0:0:0:1]"), Some("::1".into()));
        let mut old = rule("::1", "v6");
        old.host = "0:0:0:0:0:0:0:1".into();
        assert_eq!(rule_for(&[old], "::1").map(|r| r.id.as_str()), Some("v6"));
        assert_eq!(normalize("bad host"), None);
        assert_eq!(normalize("a..b"), None);
        assert!(matches("example.com", "example.com"));
        assert!(matches("example.com", "cdn.example.com"));
        assert!(!matches("example.com", "notexample.com"));
        assert!(!matches("example.com", "example.com.evil.net"));
        assert!(matches("10.0.0.1", "10.0.0.1"));
        assert!(!matches("0.0.1", "10.0.0.1"), "addresses don't match on labels");
        let rules = vec![rule("example.com", "a"), rule("video.example.com", "b"), rule("10.9.9.9", "c")];
        assert_eq!(rule_for(&rules, "x.video.example.com").map(|r| r.id.as_str()), Some("b"), "most specific wins");
        assert_eq!(rule_for(&rules, "www.example.com").map(|r| r.id.as_str()), Some("a"));
        assert_eq!(rule_for(&rules, "Example.com.").map(|r| r.id.as_str()), Some("a"));
        assert_eq!(rule_for(&rules, "10.9.9.9").map(|r| r.id.as_str()), Some("c"));
        assert!(rule_for(&rules, "example.org").is_none());
    }

    #[test]
    fn download_pins_follow_redirects() {
        let mut origin = rule("example.com", "a");
        origin.route = Route::Link { id: "one".into(), fallback: false };
        let mut target = rule("cdn.test", "b");
        target.route = Route::Link { id: "two".into(), fallback: true };
        let rules = [origin, target];
        assert_eq!(site_pin(&rules, "example.com", None), Some(("one".into(), false)));
        assert_eq!(site_pin(&rules, "other.test", Some("example.com")), Some(("one".into(), false)));
        assert_eq!(site_pin(&rules, "files.cdn.test", Some("example.com")), Some(("two".into(), true)));
        assert_eq!(site_pin(&rules, "other.test", None), None);
    }

    #[test]
    fn affinity_is_bounded() {
        let a = Affinity::default();
        for i in 0..400 {
            a.slot(&format!("r{i}")).set(Mutex::new(Arc::from("x"))).unwrap();
        }
        assert!(a.0.lock().unwrap().len() <= AFFINITY_MAX);
        let remembered = a.slot("r399");
        assert_eq!(&**remembered.get().unwrap().lock().unwrap(), "x");
        a.forget_rule("r399");
        assert!(a.slot("r399").get().is_none());
    }

    #[tokio::test]
    async fn simultaneous_first_requests_share_the_reservation() {
        let a = Affinity::default();
        let first = a.slot("bank");
        let (release, wait) = tokio::sync::oneshot::channel();
        let init = first.get_or_init(|| async {
            wait.await.unwrap();
            Mutex::new(Arc::from("first-exit"))
        });
        tokio::pin!(init);
        assert!(futures_util::poll!(&mut init).is_pending());
        let second = a.slot("bank");
        let lookup = second.get_or_init(|| async { panic!("already initialized") });
        tokio::pin!(lookup);
        assert!(futures_util::poll!(&mut lookup).is_pending());
        release.send(()).unwrap();
        init.await;
        assert_eq!(&**lookup.await.lock().unwrap(), "first-exit");
    }
}
