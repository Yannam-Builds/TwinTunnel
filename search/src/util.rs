use url::form_urlencoded::byte_serialize;

/// Public trackers added to magnets that a provider only gives as an info-hash.
/// Common trackers from ngosang/trackerslist (trackers_best).
const TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://explodie.org:6969/announce",
    "udp://tracker.qu.ax:6969/announce",
    "udp://tracker.dler.org:6969/announce",
    "udp://tracker.bittor.pw:1337/announce",
    "udp://tracker-udp.gbitt.info:80/announce",
    "udp://p4p.arenabg.com:1337/announce",
    "udp://opentracker.io:6969/announce",
    "udp://open.tracker.cl:1337/announce",
];

pub fn enc(s: &str) -> String {
    byte_serialize(s.as_bytes()).collect()
}

/// A magnet for a bare info-hash, with the display name and public trackers.
pub fn magnet_for(info_hash: &str, name: &str) -> String {
    let mut m = format!("magnet:?xt=urn:btih:{}", info_hash.trim().to_ascii_lowercase());
    if !name.is_empty() {
        m.push_str("&dn=");
        m.push_str(&enc(name));
    }
    for t in TRACKERS {
        m.push_str("&tr=");
        m.push_str(&enc(t));
    }
    m
}

/// The info-hash inside a magnet, lower-case. Base32 hashes are left as they are (lower-cased).
pub fn hash_of(magnet: &str) -> Option<String> {
    let rest = magnet.split("xt=urn:btih:").nth(1)?;
    let h: String = rest.chars().take_while(|c| *c != '&').collect();
    let h = h.trim();
    if h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(h.to_ascii_lowercase());
    }
    if h.len() == 32 {
        return base32_to_hex(h);
    }
    None
}

/// Base32 info-hash (as some magnets carry it) → hex, so the same torrent merges.
fn base32_to_hex(s: &str) -> Option<String> {
    let mut bits: u64 = 0;
    let mut n = 0;
    let mut out = Vec::with_capacity(20);
    for c in s.chars() {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u64 - 'A' as u64,
            c @ '2'..='7' => c as u64 - '2' as u64 + 26,
            _ => return None,
        };
        bits = (bits << 5) | v;
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    (out.len() == 20).then(|| out.iter().map(|b| format!("{b:02x}")).collect())
}

/// "1.4 GiB", "700 MB", "12,345 KB", "1048576" → bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().replace(',', "").replace('\u{a0}', " ");
    if s.is_empty() {
        return None;
    }
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: f64 = num.trim().parse().ok()?;
    let mult: f64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" | "bytes" => 1.0,
        "kb" | "kib" | "k" => 1024.0,
        "mb" | "mib" | "m" => 1024.0 * 1024.0,
        "gb" | "gib" | "g" => 1024.0 * 1024.0 * 1024.0,
        "tb" | "tib" | "t" => 1024.0_f64.powi(4),
        _ => return None,
    };
    Some((n * mult) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1.5 GiB"), Some(1610612736));
        assert_eq!(parse_size("700 MB"), Some(734003200));
        assert_eq!(parse_size("1,024 KiB"), Some(1048576));
        assert_eq!(parse_size("123"), Some(123));
        assert_eq!(parse_size("lots"), None);
    }

    #[test]
    fn magnets() {
        let m = magnet_for("ABCDEF0123456789ABCDEF0123456789ABCDEF01", "Debian 12 iso");
        assert!(m.starts_with("magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01&dn=Debian+12+iso&tr="));
        assert_eq!(hash_of(&m).as_deref(), Some("abcdef0123456789abcdef0123456789abcdef01"));
        assert_eq!(hash_of("magnet:?xt=urn:btih:nothex"), None);
        // base32 form of the same hash
        assert_eq!(hash_of("magnet:?xt=urn:btih:VPG66AJDIVTYTK6N54ASGRLHRGV433YB&dn=x").as_deref(), Some("abcdef0123456789abcdef0123456789abcdef01"));
    }

}

