//! HTTP for downloads, over connections the app opens straight into one network's tunnel.
//!
//! Downloads used to go through the app's own SOCKS proxy on loopback, which cost a loopback TCP
//! connection, an extra copy of every byte and two more tasks per stream. This is the small part
//! of reqwest's interface the downloader uses, on hyper, with a connector that dials through
//! the engine (same routing, data limits, speed caps and counters as the proxy).
//! TLS uses the same Mozilla root store reqwest used here (webpki-roots).

use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_util::Stream;
use http::header::{AUTHORIZATION, COOKIE, HeaderMap, HeaderName, HeaderValue, LOCATION, REFERER, USER_AGENT};
use http::{Request, StatusCode, Uri};
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client as HyperClient;
use hyper_util::client::legacy::connect::{Connected, Connection};
use hyper_util::rt::{TokioExecutor, TokioIo};

use crate::engine::Engine;
use crate::link::{Link, Metered};
use super::extra::{Extra, restrict_referer};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 10;

impl Connection for Metered {
    fn connected(&self) -> Connected {
        Connected::new()
    }
}

/// Opens connections through one network.
#[derive(Clone)]
struct Dialer {
    engine: Weak<Engine>,
    link: Arc<Link>,
}

impl tower_service::Service<Uri> for Dialer {
    type Response = TokioIo<Metered>;
    type Error = std::io::Error;
    type Future = Pin<Box<dyn std::future::Future<Output = std::io::Result<TokioIo<Metered>>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, uri: Uri) -> Self::Future {
        let (engine, link) = (self.engine.clone(), self.link.clone());
        Box::pin(async move {
            let e = engine.upgrade().ok_or_else(|| std::io::Error::other("the app is closing"))?;
            let host = uri.host().ok_or_else(|| std::io::Error::other("no host in the address"))?.trim_matches(['[', ']']).to_string();
            let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("https") { 443 } else { 80 });
            let m = tokio::time::timeout(CONNECT_TIMEOUT, e.open(Some(&link), false, &host, port))
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "connecting timed out"))?
                .map_err(std::io::Error::other)?;
            Ok(TokioIo::new(m))
        })
    }
}

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn err(e: impl std::fmt::Display) -> Error {
    // hyper's outer error ("client error (Connect)") hides the reason: take the innermost
    Error(e.to_string())
}

fn deepest(e: &(dyn std::error::Error + 'static)) -> String {
    let mut cur = e;
    while let Some(next) = cur.source() {
        cur = next;
    }
    cur.to_string()
}

type Http = HyperClient<HttpsConnector<Dialer>, Empty<Bytes>>;

/// One network's HTTP client. Cheap to clone; connections are kept for reuse.
#[derive(Clone)]
pub struct Client {
    http: Http,
    engine: Weak<Engine>,
    link: Arc<Link>,
    networks: Arc<[String]>,
    origin: Option<Arc<str>>,
    user_agent: HeaderValue,
}

impl Client {
    pub fn new(engine: &Arc<Engine>, link: &Arc<Link>, networks: &[String], source: &str, user_agent: &str) -> anyhow::Result<Client> {
        let http = Self::connect(engine, link)?;
        let user_agent = HeaderValue::from_str(user_agent).unwrap_or(HeaderValue::from_static("TwinTunnel"));
        let origin = url::Url::parse(source).ok().and_then(|u| u.host_str().map(Arc::from));
        Ok(Client { http, engine: Arc::downgrade(engine), link: link.clone(), networks: networks.into(), origin, user_agent })
    }

    fn connect(engine: &Arc<Engine>, link: &Arc<Link>) -> anyhow::Result<Http> {
        // ring explicitly: with more than one crypto backend in the build, rustls has no default
        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(rustls::crypto::ring::default_provider())?
            .https_or_http()
            .enable_all_versions()
            .wrap_connector(Dialer { engine: Arc::downgrade(engine), link: link.clone() });
        Ok(HyperClient::builder(TokioExecutor::new()).pool_idle_timeout(Duration::from_secs(60)).build(https))
    }

    pub fn get<'a>(&self, url: &str) -> RequestBuilder<'a> {
        RequestBuilder { client: self.clone(), url: url.to_string(), headers: HeaderMap::new(), extra: None }
    }
}

pub struct RequestBuilder<'a> {
    client: Client,
    url: String,
    headers: HeaderMap,
    extra: Option<&'a Extra>,
}

impl<'a> RequestBuilder<'a> {
    pub fn header<V: TryInto<HeaderValue>>(mut self, name: HeaderName, value: V) -> Self {
        if let Ok(v) = value.try_into() {
            self.headers.insert(name, v);
        }
        self
    }

    pub(super) fn browser(mut self, extra: Option<&'a Extra>) -> Self {
        self.extra = extra;
        self
    }

    /// Sends a GET, checking browser headers and the route for each redirect.
    pub async fn send(self) -> Result<Response, Error> {
        let mut url = url::Url::parse(&self.url).map_err(|e| Error(format!("bad address: {e}")))?;
        let mut headers = self.headers;
        let mut referer = self.extra.and_then(|e| e.referer.as_deref())
            .and_then(|s| url::Url::parse(s).ok()).filter(|u| matches!(u.scheme(), "http" | "https"));
        if let Some(r) = &mut referer {
            let _ = r.set_username("");
            let _ = r.set_password(None);
            r.set_fragment(None);
        }
        restrict_referer(&mut referer, &url, None);
        let engine = self.client.engine.upgrade().ok_or_else(|| Error("the app is closing".into()))?;
        for _ in 0..=MAX_REDIRECTS {
            if !matches!(url.scheme(), "http" | "https") {
                return Err(Error("invalid download address".into()));
            }
            url.set_fragment(None);
            if let Some(extra) = self.extra {
                headers.remove(COOKIE);
                headers.remove(REFERER);
                if let Some(c) = extra.cookie_header(&url).and_then(|s| HeaderValue::from_str(&s).ok()) {
                    headers.insert(COOKIE, c);
                }
                if let Some(r) = referer.as_ref().and_then(|r| HeaderValue::from_str(r.as_str()).ok()) {
                    headers.insert(REFERER, r);
                }
            }
            let host = url.host_str().ok_or_else(|| Error("no host in the address".into()))?;
            let pin = engine.site_pin(host, self.client.origin.as_deref());
            let mut candidates = vec![];
            if let Some((id, fallback)) = &pin {
                let usable = engine.usable();
                // the networks chosen for this download hold wherever a redirect leads
                let chosen = self.client.networks.is_empty() || self.client.networks.contains(id);
                candidates.extend(usable.iter().filter(|l| chosen && l.id() == *id).cloned());
                if *fallback {
                    let others = usable.into_iter()
                        .filter(|l| l.id() != *id && (self.client.networks.is_empty() || self.client.networks.contains(&l.id())))
                        .collect();
                    candidates.extend(engine.pick_from(others));
                }
            } else if engine.is_eligible(&self.client.link) {
                candidates.push(self.client.link.clone());
            }
            if candidates.is_empty() {
                return Err(Error(if pin.is_some() { "The network this site rule requires can't carry traffic, or isn't one this download may use" } else { "The download network can't carry traffic" }.into()));
            }
            let uri: Uri = url.as_str().parse().map_err(|e| Error(format!("bad address: {e}")))?;
            let mut tried = candidates.into_iter().peekable();
            let (resp, link_id) = loop {
                let link = tried.next().unwrap();
                // Check the route before using a pooled connection, too.
                let http = if Arc::ptr_eq(&link, &self.client.link) { self.client.http.clone() } else { Client::connect(&engine, &link).map_err(err)? };
                let mut req = Request::get(uri.clone()).body(Empty::<Bytes>::new()).map_err(err)?;
                *req.headers_mut() = headers.clone();
                req.headers_mut().entry(USER_AGENT).or_insert(self.client.user_agent.clone());
                match tokio::time::timeout(CONNECT_TIMEOUT + READ_TIMEOUT, http.request(req)).await {
                    Err(_) => return Err(Error("operation timed out".into())),
                    Ok(Err(e)) if e.is_connect() && tried.peek().is_some() => continue,
                    Ok(Err(e)) => return Err(Error(format!("error sending request: {}", deepest(&e)))),
                    Ok(Ok(r)) => break (r, link.id()),
                }
            };
            let status = resp.status();
            if status.is_redirection() {
                if let Some(next) = resp.headers().get(LOCATION).and_then(|l| l.to_str().ok()).and_then(|l| url.join(l).ok()) {
                    headers.remove(COOKIE);
                    headers.remove(REFERER);
                    if next.origin() != url.origin() {
                        headers.remove(AUTHORIZATION);
                    }
                    restrict_referer(&mut referer, &next, Some(&url));
                    url = next;
                    continue;
                }
            }
            let (parts, body) = resp.into_parts();
            return Ok(Response { status, headers: parts.headers, url, body, link_id });
        }
        Err(Error("too many redirects".into()))
    }
}

pub struct Response {
    status: StatusCode,
    headers: HeaderMap,
    url: url::Url,
    body: Incoming,
    pub link_id: String,
}

impl Response {
    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// The address after redirects.
    pub fn url(&self) -> &url::Url {
        &self.url
    }

    pub fn content_length(&self) -> Option<u64> {
        self.headers.get(http::header::CONTENT_LENGTH)?.to_str().ok()?.trim().parse().ok()
    }



    /// The body, piece by piece; a piece that takes longer than 30 s is an error.
    pub fn bytes_stream(self) -> impl Stream<Item = Result<Bytes, Error>> + Unpin {
        Box::pin(futures_util::stream::unfold(self.body, |mut body| async move {
            loop {
                match tokio::time::timeout(READ_TIMEOUT, body.frame()).await {
                    Err(_) => return Some((Err(Error("operation timed out".into())), body)),
                    Ok(None) => return None,
                    Ok(Some(Err(e))) => return Some((Err(Error(format!("error decoding response body: {}", deepest(&e)))), body)),
                    Ok(Some(Ok(frame))) => {
                        if let Ok(data) = frame.into_data() {
                            return Some((Ok(data), body));
                        }
                    }
                }
            }
        }))
    }
}
