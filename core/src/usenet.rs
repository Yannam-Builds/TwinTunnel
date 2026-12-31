//! Explicit handoff to an existing SABnzbd service on this computer.
use anyhow::{bail, ensure, Result};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::time::Duration;
use url::{Host, Url};

const MAX_NZB: usize = 16 * 1024 * 1024;
const MAX_REPLY: usize = 16 * 1024;
const REJECTED: &str = "SABnzbd did not accept the NZB. Check the NZB key and the service queue.";
const UNKNOWN: &str = "Could not confirm the handoff. Check the local SABnzbd service and its queue before trying again.";

pub fn check(address: &str, key: &str) -> Result<()> {
    endpoint(address)?;
    ensure!(key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()), "Enter the 32-character SABnzbd NZB key.");
    Ok(())
}

fn endpoint(address: &str) -> Result<Url> {
    const BAD: &str = "Use SABnzbd’s local HTTP API address, such as http://127.0.0.1:8080/api.";
    ensure!(address.len() <= 256, BAD);
    let mut url = Url::parse(address.trim()).map_err(|_| anyhow::anyhow!(BAD))?;
    ensure!(
        url.scheme() == "http" && url.username().is_empty() && url.password().is_none()
            && url.query().is_none() && url.fragment().is_none(),
        BAD
    );
    match url.host() {
        Some(Host::Ipv4(ip)) if ip == Ipv4Addr::LOCALHOST => {}
        Some(Host::Ipv6(ip)) if ip == Ipv6Addr::LOCALHOST => {}
        Some(Host::Domain("localhost")) => {
            url.set_host(Some("127.0.0.1")).map_err(|_| anyhow::anyhow!(BAD))?;
        }
        _ => bail!(BAD),
    }
    match url.path().trim_end_matches('/') {
        "" | "/api" => url.set_path("/api"),
        "/sabnzbd" | "/sabnzbd/api" => url.set_path("/sabnzbd/api"),
        _ => bail!(BAD),
    }
    ensure!(url.port() != Some(0), BAD);
    Ok(url)
}

fn multipart(nzb: &[u8], key: &str, name: &str, boundary: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(nzb.len() + 1024);
    for (field, value) in [("mode", "addfile"), ("output", "json"), ("apikey", key), ("nzbname", name)] {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n").as_bytes());
    }
    body.extend_from_slice(format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"nzbfile\"; filename=\"download.nzb\"\r\nContent-Type: application/x-nzb\r\n\r\n"
    ).as_bytes());
    body.extend_from_slice(nzb);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

pub async fn send(address: &str, key: &str, path: &Path) -> Result<()> {
    check(address, key)?;
    let url = endpoint(address)?;
    ensure!(
        path.is_absolute() && path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("nzb")),
        "Choose an NZB file."
    );
    let name = path.file_stem().and_then(|n| n.to_str())
        .filter(|n| n.len() <= 240 && crate::download::valid_download_name(n))
        .unwrap_or("Download");
    let file = path.to_path_buf();
    let data = tokio::task::spawn_blocking(move || crate::disk::read_limited(&file, MAX_NZB)).await
        .ok().and_then(Result::ok)
        .filter(|data| !data.is_empty())
        .ok_or_else(|| anyhow::anyhow!("Could not read the NZB file. Choose a readable file up to 16 MiB."))?;
    let boundary = format!("TwinTunnel-{}", uuid::Uuid::new_v4().simple());
    let transport = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(20))
        .build().map_err(|_| anyhow::anyhow!(UNKNOWN))?;
    let mut response = transport.post(url)
        .header(reqwest::header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
        .body(multipart(&data, key, name, &boundary))
        .send().await.map_err(|_| anyhow::anyhow!(UNKNOWN))?;
    ensure!(response.status().is_success(), REJECTED);
    let mut reply = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| anyhow::anyhow!(UNKNOWN))? {
        ensure!(chunk.len() <= MAX_REPLY.saturating_sub(reply.len()), UNKNOWN);
        reply.extend_from_slice(&chunk);
    }
    let reply: serde_json::Value = serde_json::from_slice(&reply).map_err(|_| anyhow::anyhow!(UNKNOWN))?;
    ensure!(reply["status"] == true, REJECTED);
    ensure!(reply["nzo_ids"].as_array().is_some_and(|ids| !ids.is_empty()), UNKNOWN);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_targets_only_the_local_sabnzbd_api() {
        let local = |address| endpoint(address).unwrap().to_string();
        assert_eq!(local("http://localhost:8080/"), "http://127.0.0.1:8080/api");
        assert_eq!(local("http://[::1]:8080/sabnzbd/"), "http://[::1]:8080/sabnzbd/api");
        for invalid in [
            "http://127.0.0.1.example/api",
            "http://192.168.10.2:8080/api",
            "http://user@localhost:8080/api",
            "http://127.0.0.1:0/api",
            "http://127.0.0.1:8080/api?redirect=elsewhere",
            "http://127.0.0.1:8080/another-service",
        ] {
            assert!(endpoint(invalid).is_err());
        }
    }

    #[test]
    fn upload_retains_file_bytes_and_keeps_key_in_the_request_body() {
        let data = b"<nzb>\r\n</nzb>";
        let out = multipart(data, "fixture", "Sample", "test-boundary");
        assert!(out.windows(data.len()).any(|part| part == data));
        let body = std::str::from_utf8(&out).unwrap();
        assert!(body.contains("name=\"apikey\"\r\n\r\nfixture"));
        assert!(body.contains("name=\"nzbfile\"; filename=\"download.nzb\""));
        assert!(body.ends_with("\r\n--test-boundary--\r\n"));
    }
}
