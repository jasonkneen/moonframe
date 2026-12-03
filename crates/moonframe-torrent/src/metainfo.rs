//! .torrent files: bencode read and written, and what a torrent says about
//! itself (name, size, files, private flag, `source`, trackers, info hash).
//! Riptide reads them to show what is being added and find what is
//! already seeded (cross-seeding), and writes them in the creator.

use {
    sha1::{Digest, Sha1},
    sha2::Sha256,
    std::collections::BTreeMap,
};

/// A bencoded value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Bencode {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Bencode>),
    Dict(BTreeMap<Vec<u8>, Bencode>),
}

impl Bencode {
    pub(crate) fn get(&self, key: &str) -> Option<&Bencode> {
        match self {
            Self::Dict(map) => map.get(key.as_bytes()),
            _ => None,
        }
    }

    pub(crate) fn int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn text(&self) -> Option<String> {
        match self {
            Self::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => None,
        }
    }

    pub(crate) fn list(&self) -> &[Bencode] {
        match self {
            Self::List(items) => items,
            _ => &[],
        }
    }

    /// Bencode it: dictionaries' keys sorted, as the format requires.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Int(value) => out.extend_from_slice(format!("i{value}e").as_bytes()),
            Self::Bytes(bytes) => {
                out.extend_from_slice(format!("{}:", bytes.len()).as_bytes());
                out.extend_from_slice(bytes);
            },
            Self::List(items) => {
                out.push(b'l');
                for item in items {
                    item.encode(out);
                }
                out.push(b'e');
            },
            Self::Dict(map) => {
                out.push(b'd');
                for (key, value) in map {
                    Self::Bytes(key.clone()).encode(out);
                    value.encode(out);
                }
                out.push(b'e');
            },
        }
    }
}

/// The deepest nesting read: real torrents go four or five deep.
const DEPTH: usize = 64;

/// Decode `bytes`. Returns the value and, when the top is a dictionary with
/// an `info` key, the exact bytes of that value (what the info hash is of).
pub(crate) fn decode(bytes: &[u8]) -> Result<(Bencode, Option<(usize, usize)>), String> {
    let mut info = None;
    let (value, end) = value(bytes, 0, 0, &mut info)?;
    if end != bytes.len() {
        return Err("bytes left after the torrent".to_owned());
    }
    Ok((value, info))
}

fn value(
    bytes: &[u8],
    at: usize,
    depth: usize,
    info: &mut Option<(usize, usize)>,
) -> Result<(Bencode, usize), String> {
    if depth > DEPTH {
        return Err("nested too deep".to_owned());
    }
    match bytes.get(at) {
        Some(b'i') => {
            let end = find(bytes, at + 1, b'e')?;
            let text = std::str::from_utf8(&bytes[at + 1..end]).map_err(|_| "a bad number")?;
            let number = text.parse().map_err(|_| format!("a bad number: {text}"))?;
            Ok((Bencode::Int(number), end + 1))
        },
        Some(b'l') => {
            let mut items = Vec::new();
            let mut at = at + 1;
            while bytes.get(at) != Some(&b'e') {
                let (item, next) = value(bytes, at, depth + 1, &mut None)?;
                items.push(item);
                at = next;
            }
            Ok((Bencode::List(items), at + 1))
        },
        Some(b'd') => {
            let mut map = BTreeMap::new();
            let mut at = at + 1;
            while bytes.get(at) != Some(&b'e') {
                let (key, next) = value(bytes, at, depth + 1, &mut None)?;
                let Bencode::Bytes(key) = key else {
                    return Err("a dictionary key that is not a string".to_owned());
                };
                let start = next;
                let (item, next) = value(bytes, next, depth + 1, &mut None)?;
                if depth == 0 && key == b"info" {
                    *info = Some((start, next));
                }
                map.insert(key, item);
                at = next;
            }
            Ok((Bencode::Dict(map), at + 1))
        },
        Some(b'0'..=b'9') => {
            let colon = find(bytes, at, b':')?;
            let text = std::str::from_utf8(&bytes[at..colon]).map_err(|_| "a bad length")?;
            let length: usize = text.parse().map_err(|_| "a bad length")?;
            let start = colon + 1;
            let end = start
                .checked_add(length)
                .filter(|end| *end <= bytes.len())
                .ok_or("a string past the end")?;
            Ok((Bencode::Bytes(bytes[start..end].to_vec()), end))
        },
        Some(other) => Err(format!("an unexpected byte {other:#x}")),
        None => Err("the torrent ends too soon".to_owned()),
    }
}

fn find(bytes: &[u8], from: usize, byte: u8) -> Result<usize, String> {
    bytes
        .get(from..)
        .and_then(|rest| rest.iter().position(|b| *b == byte))
        .map(|offset| from + offset)
        .ok_or_else(|| "the torrent ends too soon".to_owned())
}

/// What a .torrent says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Metainfo {
    pub name: String,
    pub size: i64,
    pub files: Vec<(String, i64)>,
    pub private: bool,
    pub source: String,
    pub trackers: Vec<String>,
    /// The torrent's ID as qBittorrent and libtorrent give it, as hex: the
    /// v1 info hash, or for a v2-only torrent the first 20 bytes of its
    /// v2 (SHA-256) one.
    pub hash: String,
    pub piece_length: i64,
    pub comment: String,
}

pub(crate) fn read(bytes: &[u8]) -> Result<Metainfo, String> {
    let (top, info_span) = decode(bytes)?;
    let info = top.get("info").ok_or("no info in the torrent")?;
    let name = info.get("name").and_then(Bencode::text).unwrap_or_default();
    let mut files = Vec::new();
    if let Some(length) = info.get("length").and_then(Bencode::int) {
        files.push((name.clone(), length));
    }
    for file in info.get("files").map(Bencode::list).unwrap_or_default() {
        let path: Vec<String> = file
            .get("path")
            .map(Bencode::list)
            .unwrap_or_default()
            .iter()
            .filter_map(Bencode::text)
            .collect();
        let length = file.get("length").and_then(Bencode::int).unwrap_or(0);
        if file
            .get("attr")
            .and_then(Bencode::text)
            .is_some_and(|attr| attr.contains('p'))
        {
            continue; // BEP 47 padding
        }
        files.push((path.join("/"), length));
    }
    // A v2-only torrent has a file tree instead.
    if files.is_empty()
        && let Some(tree) = info.get("file tree")
    {
        walk_tree(tree, &mut Vec::new(), &mut files);
    }
    let mut trackers = Vec::new();
    if let Some(announce) = top.get("announce").and_then(Bencode::text) {
        trackers.push(announce);
    }
    for tier in top
        .get("announce-list")
        .map(Bencode::list)
        .unwrap_or_default()
    {
        for url in tier.list().iter().filter_map(Bencode::text) {
            if !trackers.contains(&url) {
                trackers.push(url);
            }
        }
    }
    let v1 = info.get("pieces").is_some();
    let hash = match info_span {
        Some((start, end)) if v1 => hex(&Sha1::digest(&bytes[start..end])),
        Some((start, end)) => hex(&Sha256::digest(&bytes[start..end])[..20]),
        None => String::new(),
    };
    Ok(Metainfo {
        name,
        size: files.iter().map(|(_, size)| size).sum(),
        files,
        private: info.get("private").and_then(Bencode::int) == Some(1),
        source: info
            .get("source")
            .and_then(Bencode::text)
            .unwrap_or_default(),
        trackers,
        hash,
        piece_length: info.get("piece length").and_then(Bencode::int).unwrap_or(0),
        comment: top
            .get("comment")
            .and_then(Bencode::text)
            .unwrap_or_default(),
    })
}

fn walk_tree(node: &Bencode, path: &mut Vec<String>, files: &mut Vec<(String, i64)>) {
    let Bencode::Dict(map) = node else {
        return;
    };
    for (key, child) in map {
        if key.is_empty() {
            let length = child.get("length").and_then(Bencode::int).unwrap_or(0);
            files.push((path.join("/"), length));
        } else {
            path.push(String::from_utf8_lossy(key).into_owned());
            walk_tree(child, path, files);
            path.pop();
        }
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
