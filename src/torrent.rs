//! Smart Magnet Link Generator: real BitTorrent v1 metadata for a downloaded file
//! (bencoded info dictionary, SHA-1 piece hashes, info hash) and a magnet URI.
//! A magnet link only identifies content; nothing is published or seeded here.

use crate::core::Core;
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

pub enum B {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<B>),
    Dict(BTreeMap<Vec<u8>, B>),
}

impl B {
    pub fn s(v: &str) -> B {
        B::Bytes(v.as_bytes().to_vec())
    }
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            B::Int(i) => out.extend_from_slice(format!("i{i}e").as_bytes()),
            B::Bytes(b) => {
                out.extend_from_slice(format!("{}:", b.len()).as_bytes());
                out.extend_from_slice(b);
            }
            B::List(l) => {
                out.push(b'l');
                for x in l {
                    x.encode(out);
                }
                out.push(b'e');
            }
            B::Dict(d) => {
                // BTreeMap keeps keys sorted as raw bytes, as the spec requires.
                out.push(b'd');
                for (k, v) in d {
                    out.extend_from_slice(format!("{}:", k.len()).as_bytes());
                    out.extend_from_slice(k);
                    v.encode(out);
                }
                out.push(b'e');
            }
        }
    }
    pub fn to_vec(&self) -> Vec<u8> {
        let mut v = vec![];
        self.encode(&mut v);
        v
    }
}

/// Minimal bencode decoder (used to verify exported .torrent files).
pub fn decode(data: &[u8]) -> Option<(B, usize)> {
    match *data.first()? {
        b'i' => {
            let end = data.iter().position(|&c| c == b'e')?;
            let n: i64 = std::str::from_utf8(&data[1..end]).ok()?.parse().ok()?;
            Some((B::Int(n), end + 1))
        }
        b'l' => {
            let mut i = 1;
            let mut v = vec![];
            while *data.get(i)? != b'e' {
                let (x, n) = decode(&data[i..])?;
                v.push(x);
                i += n;
            }
            Some((B::List(v), i + 1))
        }
        b'd' => {
            let mut i = 1;
            let mut m = BTreeMap::new();
            while *data.get(i)? != b'e' {
                let (k, n) = decode(&data[i..])?;
                i += n;
                let (v, n2) = decode(&data[i..])?;
                i += n2;
                if let B::Bytes(k) = k {
                    m.insert(k, v);
                } else {
                    return None;
                }
            }
            Some((B::Dict(m), i + 1))
        }
        b'0'..=b'9' => {
            let colon = data.iter().position(|&c| c == b':')?;
            let len: usize = std::str::from_utf8(&data[..colon]).ok()?.parse().ok()?;
            let start = colon + 1;
            Some((B::Bytes(data.get(start..start + len)?.to_vec()), start + len))
        }
        _ => None,
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct TorrentInfo {
    pub info_hash: String,
    pub magnet: String,
    pub piece_length: u64,
    pub pieces: usize,
    pub size: u64,
    pub name: String,
    pub torrent_path: String,
}

/// Piece size: power of two giving roughly 1,000–2,000 pieces, 16 KiB … 16 MiB.
pub fn piece_length_for(size: u64) -> u64 {
    let mut pl: u64 = 16 * 1024;
    while pl < 16 * 1024 * 1024 && size / pl > 1500 {
        pl *= 2;
    }
    pl
}

pub fn build_torrent(file: &Path, name: &str, trackers: &[String], comment: Option<&str>) -> std::io::Result<(Vec<u8>, String, u64, usize, u64)> {
    let size = std::fs::metadata(file)?.len();
    let pl = piece_length_for(size);
    let mut f = std::fs::File::open(file)?;
    let mut pieces = Vec::with_capacity(((size / pl + 1) * 20) as usize);
    let mut buf = vec![0u8; pl as usize];
    let mut count = 0;
    loop {
        let mut filled = 0;
        while filled < buf.len() {
            let n = f.read(&mut buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break;
        }
        pieces.extend_from_slice(&Sha1::digest(&buf[..filled]));
        count += 1;
        if filled < buf.len() {
            break;
        }
    }
    let mut info = BTreeMap::new();
    info.insert(b"length".to_vec(), B::Int(size as i64));
    info.insert(b"name".to_vec(), B::s(name));
    info.insert(b"piece length".to_vec(), B::Int(pl as i64));
    info.insert(b"pieces".to_vec(), B::Bytes(pieces));
    let info = B::Dict(info);
    let info_bytes = info.to_vec();
    let hash = hex::encode(Sha1::digest(&info_bytes));
    let mut root = BTreeMap::new();
    if let Some(t) = trackers.first() {
        root.insert(b"announce".to_vec(), B::s(t));
        root.insert(b"announce-list".to_vec(), B::List(trackers.iter().map(|t| B::List(vec![B::s(t)])).collect()));
    }
    if let Some(c) = comment {
        root.insert(b"comment".to_vec(), B::s(c));
    }
    root.insert(b"created by".to_vec(), B::s(concat!("XDM ", env!("CARGO_PKG_VERSION"))));
    root.insert(b"creation date".to_vec(), B::Int(crate::util::now()));
    root.insert(b"info".to_vec(), info);
    Ok((B::Dict(root).to_vec(), hash, pl, count, size))
}

pub fn magnet_uri(info_hash: &str, name: &str, size: u64, trackers: &[String]) -> String {
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    let mut m = format!("magnet:?xt=urn:btih:{info_hash}&dn={}&xl={size}", utf8_percent_encode(name, NON_ALPHANUMERIC));
    for t in trackers {
        m.push_str(&format!("&tr={}", utf8_percent_encode(t, NON_ALPHANUMERIC)));
    }
    m
}

/// Re-read a .torrent and recompute its info hash (proves the export is valid).
pub fn verify_torrent_file(p: &Path) -> Result<String, String> {
    let data = std::fs::read(p).map_err(|e| e.to_string())?;
    let (root, _) = decode(&data).ok_or("Not valid bencode")?;
    let B::Dict(d) = root else { return Err("Not a torrent dictionary".into()) };
    let info = d.get(b"info".as_slice()).ok_or("No info dictionary")?;
    Ok(hex::encode(Sha1::digest(info.to_vec())))
}

impl Core {
    /// Create torrent metadata and a magnet link for a completed, verified download.
    /// `authorized` is the person's confirmation that they own or may share the file.
    pub async fn create_magnet(self: &Arc<Self>, id: i64, authorized: bool) -> Result<TorrentInfo, String> {
        if !authorized {
            return Err("Confirm that you own this file or have permission to share it before creating a magnet link.".into());
        }
        let d = self.get(id).ok_or("Download not found")?;
        if d.status != "completed" {
            return Err("A magnet link needs a finished, verified file. Wait for the download to complete.".into());
        }
        let path = d.full_path();
        if !path.exists() {
            return Err("The downloaded file isn't in its folder any more.".into());
        }
        let trackers: Vec<String> = self.settings().magnet_trackers.into_iter().filter(|t| t.starts_with("udp://") || t.starts_with("http://") || t.starts_with("https://")).collect();
        let name = d.file_name.clone();
        let p2 = path.clone();
        let tr = trackers.clone();
        self.set_stage(id, "Creating magnet link", None);
        let (bytes, hash, pl, count, size) = tokio::task::spawn_blocking(move || build_torrent(&p2, &name, &tr, Some("Created with XDM for content the owner is allowed to share.")))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("Couldn't read the file: {e}"))?;
        let tdir = self.paths.data_dir.join("torrents");
        std::fs::create_dir_all(&tdir).map_err(|e| e.to_string())?;
        let tpath = tdir.join(format!("{}.torrent", crate::util::sanitize_file_name(&d.file_name)));
        std::fs::write(&tpath, &bytes).map_err(|e| e.to_string())?;
        let check = verify_torrent_file(&tpath)?;
        if check != hash {
            return Err("The torrent file didn't verify, so it was discarded.".into());
        }
        let magnet = magnet_uri(&hash, &d.file_name, size, &trackers);
        self.update(id, |x| {
            x.magnet = Some(magnet.clone());
            x.info_hash = Some(hash.clone());
            x.torrent_path = Some(tpath.to_string_lossy().into());
            x.stage = None;
        });
        self.db.log_event("magnet", Some(id), &format!("Magnet link created for {}", d.file_name));
        Ok(TorrentInfo { info_hash: hash, magnet, piece_length: pl, pieces: count, size, name: d.file_name, torrent_path: tpath.to_string_lossy().into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bencode_roundtrip() {
        let mut d = BTreeMap::new();
        d.insert(b"b".to_vec(), B::Int(-3));
        d.insert(b"a".to_vec(), B::List(vec![B::s("x"), B::Int(1)]));
        let enc = B::Dict(d).to_vec();
        assert_eq!(enc, b"d1:al1:xi1ee1:bi-3ee".to_vec());
        let (dec, n) = decode(&enc).unwrap();
        assert_eq!(n, enc.len());
        assert_eq!(dec.to_vec(), enc);
    }

    /// Info hash for a known file, cross-checked with an independent Python implementation.
    #[test]
    fn known_info_hash() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("hello.txt");
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        let (bytes, hash, pl, count, size) = build_torrent(&p, "hello.txt", &[], None).unwrap();
        assert_eq!(pl, 16384);
        assert_eq!(count, 7);
        assert_eq!(size, 100_000);
        // Computed independently with Python's hashlib + a hand-written bencoder.
        assert_eq!(hash, "202137c8cbd58be624b92e4d7a260db450b22618");
        let tp = dir.path().join("t.torrent");
        std::fs::write(&tp, &bytes).unwrap();
        assert_eq!(verify_torrent_file(&tp).unwrap(), hash);
        let m = magnet_uri(&hash, "hello world.txt", size, &["udp://tracker.example:1337/announce".into()]);
        assert!(m.starts_with(&format!("magnet:?xt=urn:btih:{hash}&dn=hello%20world%2Etxt&xl=100000&tr=udp%3A%2F%2F")));
    }
}
