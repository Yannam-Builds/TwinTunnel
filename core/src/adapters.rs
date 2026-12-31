//! The computer's network adapters: the ones that can carry traffic on their own.

use crate::pin::Pin;
use serde::Serialize;
use std::net::Ipv4Addr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ethernet,
    Wifi,
    Phone,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct Adapter {
    /// What Windows calls it ("Ethernet 3"); stable across restarts and what configs refer to.
    pub name: String,
    /// The hardware's own name ("Remote NDIS based Internet Sharing Device").
    pub description: String,
    pub index: u32,
    pub ipv4: Ipv4Addr,
    pub kind: Kind,
    /// Has a default gateway, i.e. probably reaches the internet.
    pub gateway: bool,
    /// The connection's identity for data budgets: the OS's own id of the adapter, stable across
    /// renames, restarts and address changes (Windows: adapter GUID; Linux: MAC address; Android:
    /// the transport, so every mobile-data network on the phone shares one budget).
    pub key: String,
}

impl Adapter {
    pub fn pin(&self) -> Pin {
        Pin { index: self.index, name: self.name.clone() }
    }
}

/// Virtual adapters (VPN clients, VMs, our own whole-PC adapter) are skipped: merging over them
/// would send traffic into another tunnel, not out a real network.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn is_virtual(name: &str, description: &str) -> bool {
    let s = format!("{name} {description}").to_ascii_lowercase();
    [
        "loopback", "wintun", "wireguard", "twintunnel", "tap-windows", "tap adapter", "openvpn",
        "vethernet", "hyper-v", "virtualbox", "vmware", "tailscale", "zerotier", "cloudflare warp",
        "surfshark", "nordlynx", "docker", "wsl", "bluetooth", "teredo", "isatap", "6to4", "npcap",
    ]
    .iter()
    .any(|k| s.contains(k))
}

#[cfg_attr(target_os = "android", allow(dead_code))]
fn classify(name: &str, description: &str, wifi: bool) -> Kind {
    let s = format!("{name} {description}").to_ascii_lowercase();
    if ["rndis", "remote ndis", "android", "iphone", "apple mobile", "usb ethernet", "tether", "mobile broadband"]
        .iter()
        .any(|k| s.contains(k))
    {
        Kind::Phone
    } else if wifi || s.contains("wi-fi") || s.contains("wireless") || s.contains("wlan") {
        Kind::Wifi
    } else if s.contains("ethernet") || s.contains("eth") || s.contains("lan") || s.starts_with("en") {
        Kind::Ethernet
    } else {
        Kind::Other
    }
}

pub fn list() -> Vec<Adapter> {
    list_checked().unwrap_or_default()
}

#[cfg(windows)]
pub(crate) fn list_checked() -> std::io::Result<Vec<Adapter>> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::*;
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_UNSPEC, SOCKADDR_IN};

    unsafe fn wide(p: windows_sys::core::PWSTR) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut len = 0;
        // SAFETY: Windows hands back NUL-terminated UTF-16 strings that live as long as `buf`.
        unsafe {
            while *p.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
        }
    }

    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 32 * 1024;
    let mut buf: Vec<u64> = vec![]; // u64 for alignment
    let mut rc = 0;
    for _ in 0..4 {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        rc = unsafe {
            GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut size)
        };
        if rc != ERROR_BUFFER_OVERFLOW {
            break; // size now holds what is needed
        }
    }
    if rc == ERROR_NO_DATA {
        return Ok(vec![]);
    }
    if rc != NO_ERROR {
        return Err(std::io::Error::from_raw_os_error(rc as i32));
    }
    let mut out = vec![];
    let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !p.is_null() {
        let a = unsafe { &*p };
        p = a.Next;
        if a.OperStatus != IfOperStatusUp {
            continue;
        }
        let name = unsafe { wide(a.FriendlyName) };
        let description = unsafe { wide(a.Description) };
        if is_virtual(&name, &description) || a.IfType == 24 {
            continue; // 24 = software loopback
        }
        let mut ipv4 = None;
        let mut u = a.FirstUnicastAddress;
        while !u.is_null() {
            let ua = unsafe { &*u };
            u = ua.Next;
            let sa = ua.Address.lpSockaddr;
            if !sa.is_null() && unsafe { (*sa).sa_family } == AF_INET {
                let sin = unsafe { &*(sa as *const SOCKADDR_IN) };
                let ip = Ipv4Addr::from(u32::from_be(unsafe { sin.sin_addr.S_un.S_addr }));
                if !ip.is_link_local() && !ip.is_loopback() {
                    ipv4 = Some(ip);
                    break;
                }
            }
        }
        let Some(ipv4) = ipv4 else { continue };
        let mut gateway = false;
        let mut g = a.FirstGatewayAddress;
        while !g.is_null() {
            let ga = unsafe { &*g };
            g = ga.Next;
            let sa = ga.Address.lpSockaddr;
            if !sa.is_null() && unsafe { (*sa).sa_family } == AF_INET {
                gateway = true;
            }
        }
        let index = unsafe { a.Anonymous1.Anonymous.IfIndex };
        let kind = classify(&name, &description, a.IfType == 71);
        let guid = if a.AdapterName.is_null() {
            String::new()
        } else {
            // SAFETY: a NUL-terminated ANSI string that lives as long as `buf`.
            unsafe { std::ffi::CStr::from_ptr(a.AdapterName as *const std::ffi::c_char) }.to_string_lossy().into_owned()
        };
        let key = if guid.is_empty() { format!("win-name:{name}") } else { format!("win:{guid}") };
        out.push(Adapter { name, description, index, ipv4, kind, gateway, key });
    }
    Ok(out)
}

/// Android: the networks the app's Kotlin side keeps open (Wi-Fi, mobile data, USB Ethernet),
/// with the OS handle each socket is tied to. Replaced as a whole whenever one comes or goes.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct PlatformNetwork {
    pub name: String,
    pub kind: Kind,
    pub handle: u64,
    pub ipv4: Option<Ipv4Addr>,
    #[serde(default)]
    pub iface: String,
}

static PLATFORM: std::sync::RwLock<Vec<PlatformNetwork>> = std::sync::RwLock::new(Vec::new());

pub fn set_platform_networks(nets: Vec<PlatformNetwork>) {
    *PLATFORM.write().unwrap() = nets;
}

pub fn handle_of(name: &str) -> Option<u64> {
    PLATFORM.read().unwrap().iter().find(|n| n.name.eq_ignore_ascii_case(name)).map(|n| n.handle)
}

#[cfg(target_os = "android")]
pub(crate) fn list_checked() -> std::io::Result<Vec<Adapter>> {
    Ok(PLATFORM
        .read()
        .unwrap()
        .iter()
        .map(|n| Adapter {
            name: n.name.clone(),
            description: n.iface.clone(),
            // Android hands out a new handle each time a network reconnects, often with the same
            // address (mobile data's 192.0.0.2 never changes). Deriving the index from the handle
            // makes the engine see the change and rebuild the tunnel on the new network.
            index: (n.handle ^ (n.handle >> 32)) as u32,
            ipv4: n.ipv4.unwrap_or(Ipv4Addr::UNSPECIFIED),
            kind: n.kind,
            gateway: true,
            key: format!("android:{}", match n.kind {
                Kind::Phone => "mobile",
                Kind::Wifi => "wifi",
                Kind::Ethernet => "ethernet",
                Kind::Other => "other",
            }),
        })
        .collect())
}

#[cfg(all(not(windows), not(target_os = "android")))]
pub(crate) fn list_checked() -> std::io::Result<Vec<Adapter>> {
    let gateways: Vec<String> = std::fs::read_to_string("/proc/net/route")
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() > 2 && f[1] == "00000000").then(|| f[0].to_string())
        })
        .collect();
    let mut out: Vec<Adapter> = vec![];
    for i in if_addrs::get_if_addrs()? {
        let std::net::IpAddr::V4(ip) = i.ip() else { continue };
        if i.is_loopback() || ip.is_link_local() || out.iter().any(|a| a.name == i.name) {
            continue;
        }
        let description = std::fs::read_to_string(format!("/sys/class/net/{}/device/uevent", i.name)).unwrap_or_default();
        if is_virtual(&i.name, "") || i.name.starts_with("tun") || i.name.starts_with("wg") || i.name.starts_with("br-") || i.name.starts_with("veth") {
            continue;
        }
        let index = std::fs::read_to_string(format!("/sys/class/net/{}/ifindex", i.name))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        let wifi = std::path::Path::new(&format!("/sys/class/net/{}/wireless", i.name)).exists();
        let mac = std::fs::read_to_string(format!("/sys/class/net/{}/address", i.name)).unwrap_or_default().trim().to_string();
        let key = if mac.is_empty() || mac == "00:00:00:00:00:00" { format!("linux-name:{}", i.name) } else { format!("linux:{mac}") };
        out.push(Adapter {
            key,
            kind: classify(&i.name, &description, wifi),
            description: description.lines().find_map(|l| l.strip_prefix("DRIVER=")).unwrap_or("").to_string(),
            gateway: gateways.contains(&i.name),
            name: i.name,
            index,
            ipv4: ip,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classifies() {
        assert_eq!(classify("Ethernet 3", "Remote NDIS based Internet Sharing Device", false), Kind::Phone);
        assert_eq!(classify("Wi-Fi", "Intel(R) Wi-Fi 6 AX201", true), Kind::Wifi);
        assert_eq!(classify("Ethernet", "Realtek PCIe GbE Family Controller", false), Kind::Ethernet);
        assert!(is_virtual("vEthernet (WSL)", "Hyper-V Virtual Ethernet Adapter"));
        assert!(is_virtual("TwinTunnel", "Wintun Userspace Tunnel"));
        assert!(!is_virtual("Ethernet", "Intel(R) Ethernet Connection I219-V"));
    }
}
