//! Standard WireGuard .conf files (wgcf/WARP, Surfshark, Mullvad, Proton, ...).

use anyhow::{anyhow, bail, Context, Result};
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
    pub allow_ipv6: bool,
}

fn key(s: &str) -> Result<[u8; 32]> {
    let b = STANDARD.decode(s.trim()).map_err(|_| anyhow!("expected a base64 key"))?;
    b.try_into().map_err(|_| anyhow!("expected a 32-byte key"))
}

fn list(v: &str) -> impl Iterator<Item = &str> {
    v.split(',').map(str::trim).filter(|s| !s.is_empty())
}

fn full_route(ranges: &mut [(u128, u128)], max: u128) -> bool {
    ranges.sort_unstable();
    let mut next = 0;
    for &(start, end) in ranges.iter() {
        if start > next {
            return false;
        }
        if end == max {
            return true;
        }
        next = next.max(end + 1);
    }
    false
}

impl WgConf {
    pub fn parse(text: &str) -> Result<WgConf> {
        let (mut private, mut public, mut psk, mut endpoint) = (None, None, None, None);
        let (mut addresses, mut dns) = (vec![], vec![]);
        let (mut mtu, mut keepalive) = (1280usize, 25u16);
        let mut peer = false;
        let (mut ipv4_routes, mut ipv6_routes) = (vec![], vec![]);
        let mut section = String::new();
        for raw in text.lines() {
            let line = raw.split(['#', ';']).next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                section = line.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
                if section == "peer" {
                    if peer {
                        bail!("TwinTunnel supports only one WireGuard peer per config");
                    }
                    peer = true;
                }
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            match (section.as_str(), k.as_str()) {
                ("interface", "privatekey") => private = Some(key(v).context("Invalid PrivateKey")?),
                ("interface", "address") => {
                    for a in list(v) {
                        let ip = a.split('/').next().unwrap_or(a);
                        addresses.push(ip.parse().map_err(|_| anyhow!("bad Address {a:?}"))?);
                    }
                }
                ("interface", "dns") => dns.extend(list(v).filter_map(|a| a.parse::<IpAddr>().ok())),
                ("interface", "mtu") => mtu = v.parse().unwrap_or(1280),
                ("peer", "publickey") => public = Some(key(v).context("Invalid PublicKey")?),
                ("peer", "presharedkey") => psk = Some(key(v).context("Invalid PresharedKey")?),
                ("peer", "allowedips") => {
                    for route in list(v) {
                        let (ip, prefix) = route.split_once('/').unwrap_or((route, ""));
                        let (addr, bits, max, ranges) = match ip.parse::<IpAddr>() {
                            Ok(IpAddr::V4(ip)) => (u32::from(ip) as u128, 32, u32::MAX as u128, &mut ipv4_routes),
                            Ok(IpAddr::V6(ip)) => (u128::from(ip), 128, u128::MAX, &mut ipv6_routes),
                            Err(_) => bail!("Invalid address in AllowedIPs"),
                        };
                        let prefix = if route.contains('/') {
                            prefix.parse::<u32>().ok().filter(|&p| p <= bits).ok_or_else(|| anyhow!("Invalid prefix in AllowedIPs"))?
                        } else { bits };
                        let host = max.checked_shr(prefix).unwrap_or(0);
                        ranges.push((addr & !host, addr | host));
                    }
                }
                ("peer", "endpoint") => endpoint = Some(v.to_string()),
                ("peer", "persistentkeepalive") => {
                    keepalive = if v.eq_ignore_ascii_case("off") { 0 } else {
                        v.parse().map_err(|_| anyhow!("Invalid PersistentKeepalive (use 0 to 65535 seconds or off)"))?
                    };
                }
                _ => {}
            }
        }
        let (Some(private_key), Some(peer_public), Some(endpoint)) = (private, public, endpoint) else {
            bail!("not a complete WireGuard config (needs PrivateKey, PublicKey and Endpoint)");
        };
        if addresses.is_empty() {
            bail!("the config has no Address");
        }
        if ipv4_routes.is_empty() && ipv6_routes.is_empty() {
            // left out: some providers' files rely on the client to route everything
            ipv4_routes.push((0, u32::MAX as u128));
            ipv6_routes.push((0, u128::MAX));
        }
        if !full_route(&mut ipv4_routes, u32::MAX as u128) {
            bail!("AllowedIPs must cover all IPv4 addresses (0.0.0.0/0)");
        }
        let allow_ipv6 = !ipv6_routes.is_empty();
        if allow_ipv6 && !full_route(&mut ipv6_routes, u128::MAX) {
            bail!("AllowedIPs must cover all IPv6 addresses (::/0) or omit IPv6");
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
            // a tunnel that has gone quiet counts as down here, so one without keepalives would
            // drop out whenever it's idle
            keepalive: if keepalive == 0 { 25 } else { keepalive },
            allow_ipv6,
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
        let routes = if self.allow_ipv6 { "0.0.0.0/0, ::/0" } else { "0.0.0.0/0" };
        s += &format!("AllowedIPs = {routes}\nEndpoint = {}\nPersistentKeepalive = {}\n", self.endpoint, self.keepalive);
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

    #[test]
    fn preserves_ipv4_only_and_always_keeps_alive() {
        let text = WARP.replace(", ::/0", "");
        for value in ["0", "off"] {
            let conf = WgConf::parse(&format!("{text}PersistentKeepalive = {value}\n")).unwrap();
            assert!(!conf.allow_ipv6);
            assert_eq!(conf.keepalive, 25);
            assert_eq!(WgConf::parse(&conf.to_text()).unwrap(), conf);
        }
    }

    #[test]
    fn rejects_split_routes_and_multiple_peers() {
        let split = WARP.replace("0.0.0.0/0", "10.0.0.0/8");
        assert!(WgConf::parse(&split).unwrap_err().to_string().contains("AllowedIPs"));
        let peers = format!("{WARP}\n[Peer]\n");
        assert!(WgConf::parse(&peers).unwrap_err().to_string().contains("only one"));
        let split_v6 = WARP.replace("::/0", "fd00::/8");
        assert!(WgConf::parse(&split_v6).unwrap_err().to_string().contains("AllowedIPs"));
        let full = WARP.replace("0.0.0.0/0", "10.0.0.0/8, 128.0.0.0/1, 0.0.0.0/1");
        assert_eq!(WgConf::parse(&full).unwrap(), WgConf::parse(WARP).unwrap());
    }

    #[test]
    fn key_errors_name_the_field_without_echoing_input() {
        let (first, rest) = WARP.split_once("Address").unwrap();
        let private = WgConf::parse(&format!("[Interface]\nPrivateKey = invalid-secret\nAddress{rest}")).unwrap_err();
        let psk = WgConf::parse(&format!("{first}Address{rest}PresharedKey = c2VjcmV0\n")).unwrap_err();
        assert!(private.to_string().contains("PrivateKey"));
        assert!(!format!("{private:#}").contains("invalid-secret"));
        assert!(psk.to_string().contains("PresharedKey"));
        assert!(!format!("{psk:#}").contains("c2VjcmV0"));
    }
}
