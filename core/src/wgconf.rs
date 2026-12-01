//! Standard WireGuard .conf files (wgcf/WARP, Surfshark, Mullvad, Proton, ...).

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::net::IpAddr;

#[derive(Debug, Clone, PartialEq)]
pub struct WgConf {
    pub private_key: [u8; 32],
    pub addresses: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
    pub mtu: usize,
    pub peer_public: [u8; 32],
    pub preshared: Option<[u8; 32]>,
    pub endpoint: String,
    pub keepalive: u16,
}

fn key(s: &str) -> Result<[u8; 32]> {
    let b = STANDARD.decode(s.trim()).map_err(|_| anyhow!("bad key {s:?}"))?;
    b.try_into().map_err(|_| anyhow!("key {s:?} is not 32 bytes"))
}

fn list(v: &str) -> impl Iterator<Item = &str> {
    v.split(',').map(str::trim).filter(|s| !s.is_empty())
}

impl WgConf {
    pub fn parse(text: &str) -> Result<WgConf> {
        let (mut private, mut public, mut psk, mut endpoint) = (None, None, None, None);
        let (mut addresses, mut dns) = (vec![], vec![]);
        let (mut mtu, mut keepalive) = (1280usize, 25u16);
        let mut section = String::new();
        for raw in text.lines() {
            let line = raw.split(['#', ';']).next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                section = line.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            match (section.as_str(), k.as_str()) {
                ("interface", "privatekey") => private = Some(key(v)?),
                ("interface", "address") => {
                    for a in list(v) {
                        let ip = a.split('/').next().unwrap_or(a);
                        addresses.push(ip.parse().map_err(|_| anyhow!("bad Address {a:?}"))?);
                    }
                }
                ("interface", "dns") => dns.extend(list(v).filter_map(|a| a.parse::<IpAddr>().ok())),
                ("interface", "mtu") => mtu = v.parse().unwrap_or(1280),
                ("peer", "publickey") => public = Some(key(v)?),
                ("peer", "presharedkey") => psk = Some(key(v)?),
                ("peer", "endpoint") => endpoint = Some(v.to_string()),
                ("peer", "persistentkeepalive") => keepalive = v.parse().unwrap_or(25),
                _ => {}
            }
        }
        let (Some(private_key), Some(peer_public), Some(endpoint)) = (private, public, endpoint) else {
            bail!("not a complete WireGuard config (needs PrivateKey, PublicKey and Endpoint)");
        };
        if addresses.is_empty() {
            bail!("the config has no Address");
        }
        if dns.is_empty() {
            dns.push("1.1.1.1".parse().unwrap());
        }
        Ok(WgConf {
            private_key,
            addresses,
            dns,
            mtu: mtu.clamp(576, 1500),
            peer_public,
            preshared: psk,
            endpoint,
            keepalive: if keepalive == 0 { 25 } else { keepalive },
        })
    }

    /// Short provider name from the server address.
    pub fn provider(&self) -> &'static str {
        let e = self.endpoint.to_ascii_lowercase();
        if e.contains("cloudflareclient") || e.starts_with("162.159.") || e.starts_with("188.114.9") {
            "Cloudflare WARP"
        } else if e.contains("surfshark") {
            "Surfshark"
        } else if e.contains("mullvad") {
            "Mullvad"
        } else if e.contains("protonvpn") {
            "Proton VPN"
        } else {
            "WireGuard"
        }
    }

    pub fn to_text(&self) -> String {
        let addrs: Vec<String> = self
            .addresses
            .iter()
            .map(|a| if a.is_ipv4() { format!("{a}/32") } else { format!("{a}/128") })
            .collect();
        let dns: Vec<String> = self.dns.iter().map(|d| d.to_string()).collect();
        let mut s = format!(
            "[Interface]\nPrivateKey = {}\nAddress = {}\nDNS = {}\nMTU = {}\n\n[Peer]\nPublicKey = {}\n",
            STANDARD.encode(self.private_key),
            addrs.join(", "),
            dns.join(", "),
            self.mtu,
            STANDARD.encode(self.peer_public)
        );
        if let Some(p) = self.preshared {
            s += &format!("PresharedKey = {}\n", STANDARD.encode(p));
        }
        s += &format!(
            "AllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = {}\nPersistentKeepalive = {}\n",
            self.endpoint, self.keepalive
        );
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WARP: &str = "[Interface]\nPrivateKey = AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=\nAddress = 172.16.0.2/32, 2606:4700:110:8a36::1/128\nDNS = 1.1.1.1\nMTU = 1280\n\n[Peer]\nPublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = engage.cloudflareclient.com:2408\n";

    #[test]
    fn parses_wgcf_profile() {
        let c = WgConf::parse(WARP).unwrap();
        assert_eq!(c.addresses.len(), 2);
        assert_eq!(c.mtu, 1280);
        assert_eq!(c.provider(), "Cloudflare WARP");
        assert_eq!(WgConf::parse(&c.to_text()).unwrap(), c);
    }

    #[test]
    fn rejects_incomplete() {
        assert!(WgConf::parse("[Interface]\nAddress = 10.0.0.2/32\n").is_err());
    }
}
