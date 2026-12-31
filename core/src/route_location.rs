//! On-demand exit-country checks through the engine's per-link SOCKS routes.

use crate::engine::Engine;
use crate::link::{Link, LinkState};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

// An IP literal keeps even a direct link from having to resolve the trace server via system DNS.
pub(crate) const TRACE_HOST: &str = "1.1.1.1";
pub(crate) const TRACE_SOCKS_PASSWORD: &str = "route-location";
const MAX_BODY_BYTES: usize = 2048;
const MAX_CONCURRENT: usize = 4;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);

struct Route {
    id: String,
    link: Arc<Link>,
    revision: u64,
}

impl Route {
    fn new(link: Arc<Link>) -> Self {
        Self {
            id: link.id(),
            revision: link.route_revision(),
            link,
        }
    }

    fn is_current(&self, engine: &Engine) -> bool {
        !engine.frozen.load(Ordering::Acquire)
            && engine.is_eligible(&self.link)
            && matches!(self.link.state(), LinkState::Up | LinkState::NoInternet)
            && self.link.route_revision() == self.revision
    }
}

#[derive(Default)]
pub struct RouteLocations(Vec<(Route, String)>);

impl RouteLocations {
    pub async fn check(engine: &Engine) -> Self {
        let Some(listen) = engine.internal_proxy_addr() else {
            return Self::default();
        };
        let routes: Vec<_> = engine.usable().into_iter().map(Route::new).collect();
        let locations = stream::iter(routes)
            .map(|route| async move {
                if !route.is_current(engine) {
                    return None;
                }
                let country = check_country(listen, &route.id).await?;
                route.is_current(engine).then_some((route, country))
            })
            .buffer_unordered(MAX_CONCURRENT)
            .filter_map(std::future::ready)
            .collect()
            .await;
        Self(locations)
    }

    /// Discard results from removed, blocked or reconnected routes each time the UI publishes.
    pub fn snapshot(&mut self, engine: &Engine) -> Value {
        self.0.retain(|(route, _)| route.is_current(engine));
        Value::Object(
            self.0
                .iter()
                .map(|(route, country)| (route.id.clone(), json!({"country": country})))
                .collect(),
        )
    }
}

async fn check_country(listen: &str, id: &str) -> Option<String> {
    let username = format!("link-{id}");
    if username.len() > usize::from(u8::MAX) {
        return None;
    }
    let proxy = reqwest::Proxy::all(format!("socks5h://{listen}"))
        .ok()?
        .basic_auth(&username.replace('%', "%25"), TRACE_SOCKS_PASSWORD);
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(REQUEST_TIMEOUT)
        .build()
        .ok()?;
    let mut response = client
        .get(format!("https://{TRACE_HOST}/cdn-cgi/trace"))
        .send()
        .await
        .ok()?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|len| len > MAX_BODY_BYTES as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_BODY_BYTES - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    trace_country(&body)
}

fn trace_country(body: &[u8]) -> Option<String> {
    if body.len() > MAX_BODY_BYTES {
        return None;
    }
    let mut locations = std::str::from_utf8(body)
        .ok()?
        .lines()
        .filter_map(|line| line.strip_prefix("loc="));
    let country = locations.next()?;
    if locations.next().is_some()
        || !matches!(country.as_bytes(), [b'A'..=b'Z', b'A'..=b'Z'])
        || matches!(country, "XX" | "ZZ")
    {
        return None;
    }
    Some(country.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_one_strict_country_value() {
        assert_eq!(
            trace_country(b"ip=192.0.2.1\r\ncolo=ZRH\r\nloc=CH\r\nwarp=on\r\n"),
            Some("CH".into())
        );
        for body in [
            "ip=192.0.2.1\ncolo=ZRH\n",
            "LOC=CH",
            "loc=ch",
            "loc=C1",
            "loc=ÇH",
            "loc=USA",
            "loc=",
            "loc=X",
            "loc=XX",
            "loc=ZZ",
            "loc= CH",
            "loc=CH ",
            "loc=CH\nloc=DE",
        ] {
            assert_eq!(trace_country(body.as_bytes()), None, "{body:?}");
        }
        assert_eq!(trace_country(b"loc=CH\n\xff"), None);
        let oversized = format!("loc=CH\n{}", "x".repeat(MAX_BODY_BYTES));
        assert_eq!(trace_country(oversized.as_bytes()), None);
    }

    #[test]
    fn removes_results_after_a_reconnection_or_removal() {
        let dir = std::env::temp_dir().join(format!("tt-route-location-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), br##"{"links":[{"id":"a","name":"Synthetic","adapter":"fixture","vpn":null,"weight":1.0,"color":"#60a5fa","enabled":true}]}"##).unwrap();
        let engine = Engine::load(&dir).unwrap();
        let link = engine.link("a").unwrap();
        link.set_state(LinkState::Up);
        let mut locations = RouteLocations(vec![(Route::new(link.clone()), "CH".into())]);
        assert_eq!(locations.snapshot(&engine), json!({"a":{"country":"CH"}}));

        link.set_state(LinkState::NoAdapter);
        link.set_state(LinkState::Up);
        assert_eq!(locations.snapshot(&engine), json!({}));

        let mut locations = RouteLocations(vec![(Route::new(link), "DE".into())]);
        engine.remove_link("a").unwrap();
        assert_eq!(locations.snapshot(&engine), json!({}));
        drop(engine);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
