//! Licence key format: `XDMM-XXXXX-XXXXX-XXXXX-XXXXX`.
//!
//! The 20 characters after the prefix use Crockford base32
//! (`0-9`, `A-Z` without `I L O U`). The first 18 are random (90 bits); the
//! last two encode a checksum: `sum((i + 1) * value_i) mod 1021` over the 18
//! payload symbols, written as two base32 digits. Because 1021 is prime and
//! larger than any symbol difference, every single-character substitution
//! and every adjacent transposition inside the payload is detected.
//!
//! Parsing is forgiving: case-insensitive, dashes/spaces optional, and the
//! Crockford aliases `O -> 0`, `I/L -> 1` are accepted.

use rand::rngs::OsRng;
use rand::RngCore;

use crate::util::sha256_hex;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const PREFIX: &[u8; 4] = b"XDMM";
const BODY_LEN: usize = 20;
const PAYLOAD_LEN: usize = 18;
const MODULUS: u32 = 1021;

fn decode_char(c: u8) -> Option<u8> {
    let c = match c.to_ascii_uppercase() {
        b'O' => b'0',
        b'I' | b'L' => b'1',
        other => other,
    };
    ALPHABET.iter().position(|&a| a == c).map(|p| p as u8)
}

fn checksum(payload: &[u8]) -> [u8; 2] {
    let sum = payload.iter().enumerate().map(|(i, &v)| (i as u32 + 1) * v as u32).sum::<u32>() % MODULUS;
    [(sum / 32) as u8, (sum % 32) as u8]
}

fn format_key(values: &[u8]) -> String {
    let mut out = String::from("XDMM");
    for (i, &v) in values.iter().enumerate() {
        if i % 5 == 0 {
            out.push('-');
        }
        out.push(ALPHABET[v as usize] as char);
    }
    out
}

/// Canonical form of a licence key (`XDMM-XXXXX-...`), or `None` if it is not
/// well formed (wrong length, prefix, characters or checksum).
pub(crate) fn normalize(key: &str) -> Option<String> {
    let compact: Vec<u8> = key.bytes().filter(|b| !matches!(b, b'-' | b' ' | b'\t' | b'\r' | b'\n')).collect();
    if compact.len() != PREFIX.len() + BODY_LEN || !compact[..4].eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let values: Vec<u8> = compact[4..].iter().map(|&c| decode_char(c)).collect::<Option<_>>()?;
    if checksum(&values[..PAYLOAD_LEN]) != [values[PAYLOAD_LEN], values[PAYLOAD_LEN + 1]] {
        return None;
    }
    Some(format_key(&values))
}

/// True if `key` is a syntactically valid XDM licence key with a
/// correct checksum. Use it client-side to catch typos before contacting the
/// server. It does not say whether the key exists.
pub fn license_key_is_well_formed(key: &str) -> bool {
    normalize(key).is_some()
}

/// Generate a fresh random key in canonical form.
pub(crate) fn generate() -> String {
    let mut raw = [0u8; PAYLOAD_LEN];
    OsRng.fill_bytes(&mut raw);
    let mut values: Vec<u8> = raw.iter().map(|b| b & 31).collect();
    values.extend_from_slice(&checksum(&values));
    format_key(&values)
}

/// Last four characters of a canonical key, shown to admins and in entitlements.
pub(crate) fn hint(canonical: &str) -> String {
    canonical[canonical.len() - 4..].to_string()
}

/// Peppered hash stored in the database instead of the key.
pub(crate) fn hash_key(pepper: &[u8; 32], canonical: &str) -> String {
    let mut data = Vec::with_capacity(32 + canonical.len());
    data.extend_from_slice(pepper);
    data.extend_from_slice(canonical.as_bytes());
    sha256_hex(&data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_are_well_formed() {
        for _ in 0..500 {
            let k = generate();
            assert_eq!(k.len(), 28);
            assert!(k.starts_with("XDMM-"));
            assert_eq!(normalize(&k).as_deref(), Some(k.as_str()));
        }
    }

    #[test]
    fn every_single_substitution_and_adjacent_swap_is_detected() {
        for _ in 0..50 {
            let k = generate();
            let compact: Vec<u8> = k.bytes().filter(|&b| b != b'-').collect();
            for pos in 4..compact.len() {
                for &c in ALPHABET.iter() {
                    if c == compact[pos] {
                        continue;
                    }
                    let mut m = compact.clone();
                    m[pos] = c;
                    assert!(normalize(std::str::from_utf8(&m).unwrap()).is_none());
                }
            }
            for pos in 4..4 + PAYLOAD_LEN - 1 {
                if compact[pos] == compact[pos + 1] {
                    continue;
                }
                let mut m = compact.clone();
                m.swap(pos, pos + 1);
                assert!(normalize(std::str::from_utf8(&m).unwrap()).is_none());
            }
        }
    }
}
