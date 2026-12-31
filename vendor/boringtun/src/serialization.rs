use std::convert::TryInto;

pub(crate) struct KeyBytes(pub [u8; 32]);

impl std::str::FromStr for KeyBytes {
    type Err = &'static str;

    /// Can parse a secret key from a hex or base64 encoded string.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut internal = [0u8; 32];

        match s.len() {
            64 if s.is_ascii() => {
                // Try to parse as hex
                for i in 0..32 {
                    internal[i] = u8::from_str_radix(&s[i * 2..=i * 2 + 1], 16)
                        .map_err(|_| "Illegal character in key")?;
                }
            }
            43 | 44 => {
                // Try to parse as base64
                internal = base64::decode(s).ok().and_then(|bytes| bytes.try_into().ok())
                    .ok_or("Illegal character in key")?;
            }
            _ => return Err("Illegal key size"),
        }

        Ok(KeyBytes(internal))
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_base64_and_non_ascii_hex() {
        assert!("!".repeat(44).parse::<KeyBytes>().is_err());
        assert!(format!("a?{}", "0".repeat(61)).parse::<KeyBytes>().is_err());
    }
}
