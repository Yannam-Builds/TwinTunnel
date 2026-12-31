//! Free Cloudflare WARP accounts, registered straight from the app (what wgcf does).
//! Each call makes a new account with its own key, which is what each tunnel needs.

use crate::wgconf::WgConf;
use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use boringtun::x25519::{PublicKey, StaticSecret};
use serde::Deserialize;

const API: &str = "https://api.cloudflareclient.com/v0a2483/reg";
const CLIENT_VERSION: &str = "a-6.81-2410012252.0";

#[derive(Deserialize)]
struct Reg {
    config: RegConfig,
}
#[derive(Deserialize)]
struct RegConfig {
    interface: RegInterface,
    peers: Vec<RegPeer>,
}
#[derive(Deserialize)]
struct RegInterface {
    addresses: RegAddresses,
}
#[derive(Deserialize)]
struct RegAddresses {
    v4: String,
    v6: String,
}
#[derive(Deserialize)]
struct RegPeer {
    public_key: String,
    endpoint: RegEndpoint,
}
#[derive(Deserialize)]
struct RegEndpoint {
    host: String,
}

/// Turns the API's answer into a WireGuard config for our private key.
fn conf_from(reply: &str, private: [u8; 32]) -> Result<WgConf> {
    let r: Reg = serde_json::from_str(reply).context("unexpected answer from Cloudflare")?;
    let peer = r.config.peers.first().ok_or_else(|| anyhow!("Cloudflare sent no server"))?;
    let strip = |a: &str| a.split('/').next().unwrap_or(a).to_string();
    let text = format!(
        "[Interface]\nPrivateKey = {}\nAddress = {}/32, {}/128\nDNS = 1.1.1.1, 1.0.0.1\nMTU = 1280\n\n[Peer]\nPublicKey = {}\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = {}\nPersistentKeepalive = 25\n",
        STANDARD.encode(private),
        strip(&r.config.interface.addresses.v4),
        strip(&r.config.interface.addresses.v6),
        peer.public_key,
        // the API sometimes leaves the port off; WARP listens on 2408
        if peer.endpoint.host.contains(':') { peer.endpoint.host.clone() } else { format!("{}:2408", peer.endpoint.host) }
    );
    WgConf::parse(&text)
}

/// Registers a new free WARP account and returns its WireGuard config.
pub async fn register() -> Result<WgConf> {
    let mut private = [0u8; 32];
    for b in private.iter_mut() {
        *b = rand::random();
    }
    let secret = StaticSecret::from(private);
    let public = PublicKey::from(&secret);
    let body = serde_json::json!({
        "key": STANDARD.encode(public.as_bytes()),
        "install_id": "",
        "fcm_token": "",
        "tos": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "model": "PC",
        "locale": "en_US",
        "device_type": "Android",
    });
    // The registration API only accepts TLS 1.2.
    let client = reqwest::Client::builder()
        .max_tls_version(reqwest::tls::Version::TLS_1_2)
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let reply = client
        .post(API)
        .header("CF-Client-Version", CLIENT_VERSION)
        .header("Accept", "application/json; charset=UTF-8")
        .json(&body)
        .send()
        .await
        .context("could not reach Cloudflare")?
        .error_for_status()
        .context("Cloudflare refused the registration")?
        .text()
        .await?;
    conf_from(&reply, private)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builds_config_from_reply() {
        let reply = r#"{"id":"x","token":"t","account":{"license":"L","warp_plus":false},
          "config":{"client_id":"AAAA","interface":{"addresses":{"v4":"172.16.0.2","v6":"2606:4700:110:8f3c::1"}},
          "peers":[{"public_key":"bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=",
          "endpoint":{"host":"engage.cloudflareclient.com:2408","v4":"162.159.192.7:0","v6":"[2606:4700:d0::a29f:c007]:0"}}]}}"#;
        let c = conf_from(reply, [7u8; 32]).unwrap();
        assert_eq!(c.endpoint, "engage.cloudflareclient.com:2408");
        assert_eq!(c.addresses.len(), 2);
        assert_eq!(c.provider(), "Cloudflare WARP");
        assert_eq!(c.private_key, [7u8; 32]);
    }
}
