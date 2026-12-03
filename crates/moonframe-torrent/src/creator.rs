//! The torrent creator: hashes a file or folder into a v1 .torrent, with
//! the private flag and a `source` tag as private trackers ask (the tag
//! makes the info hash differ per tracker, so one file can be uploaded to
//! several). It runs on a thread of its own, reporting progress, as a big
//! folder takes minutes.

use {
    crate::metainfo::{Bencode, hex},
    sha1::{Digest, Sha1},
    std::{
        collections::BTreeMap,
        fs::{self, File},
        io::Read,
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        thread,
    },
};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Request {
    /// The file or folder to share.
    pub source: PathBuf,
    /// Where the .torrent goes.
    pub output: PathBuf,
    /// Announce URLs; a blank line starts a new tier.
    pub trackers: String,
    pub private: bool,
    /// The `source` tag (the tracker's short name).
    pub tag: String,
    pub comment: String,
    /// 0: chosen from the size.
    pub piece_length: u64,
    /// Leave out files whose names start with a dot (.DS_Store and the like).
    pub skip_hidden: bool,
}

/// How a creation is going, shared with its thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Progress {
    pub done: u64,
    pub total: u64,
    /// The info hash once finished.
    pub hash: Option<String>,
    pub error: Option<String>,
    pub finished: bool,
}

pub(crate) struct Job {
    pub request: Request,
    pub progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
}

impl Job {
    pub(crate) fn start(request: Request) -> Self {
        let progress = Arc::new(Mutex::new(Progress::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let job = Self {
            request: request.clone(),
            progress: Arc::clone(&progress),
            cancel: Arc::clone(&cancel),
        };
        thread::spawn(move || {
            let result = create(&request, &progress, &cancel);
            if let Ok(mut progress) = progress.lock() {
                match result {
                    Ok(hash) => progress.hash = Some(hash),
                    Err(problem) => progress.error = Some(problem),
                }
                progress.finished = true;
            }
        });
        job
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn progress(&self) -> Progress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }
}

/// The files under `source`, as paths relative to it, sorted.
pub(crate) fn files(source: &Path, skip_hidden: bool) -> Result<Vec<(PathBuf, u64)>, String> {
    let meta = fs::metadata(source).map_err(|e| format!("{}: {e}", source.display()))?;
    if meta.is_file() {
        return Ok(vec![(PathBuf::new(), meta.len())]);
    }
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(relative) = stack.pop() {
        let folder = source.join(&relative);
        let entries = fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            if skip_hidden && name.to_string_lossy().starts_with('.') {
                continue;
            }
            let path = relative.join(&name);
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                let size = entry.metadata().map_err(|e| e.to_string())?.len();
                out.push((path, size));
            }
        }
    }
    out.sort();
    if out.is_empty() {
        return Err(format!("{} holds no files", source.display()));
    }
    Ok(out)
}

/// A piece length for `total` bytes: a power of two giving about 1,500
/// pieces, between 16 KiB and 16 MiB.
pub(crate) fn piece_length(total: u64) -> u64 {
    let mut length: u64 = 16 * 1024;
    while length < 16 * 1024 * 1024 && total / length > 1500 {
        length *= 2;
    }
    length
}

/// The announce list as tiers: one URL a line, a blank line between tiers.
pub(crate) fn tiers(text: &str) -> Vec<Vec<String>> {
    let mut tiers = vec![Vec::new()];
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            if tiers.last().is_some_and(|tier| !tier.is_empty()) {
                tiers.push(Vec::new());
            }
        } else if let Some(tier) = tiers.last_mut() {
            tier.push(line.to_owned());
        }
    }
    tiers.retain(|tier| !tier.is_empty());
    tiers
}

fn create(
    request: &Request,
    progress: &Mutex<Progress>,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let files = files(&request.source, request.skip_hidden)?;
    let total: u64 = files.iter().map(|(_, size)| size).sum();
    let piece = if request.piece_length > 0 {
        request.piece_length
    } else {
        piece_length(total)
    };
    if let Ok(mut p) = progress.lock() {
        p.total = total;
    }
    let mut pieces = Vec::new();
    let mut hasher = Sha1::new();
    let mut in_piece = 0u64;
    let mut buffer = vec![0u8; 1 << 20];
    let mut done = 0u64;
    for (relative, _) in &files {
        let path = if relative.as_os_str().is_empty() {
            request.source.clone()
        } else {
            request.source.join(relative)
        };
        let mut file = File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            let want = usize::try_from((piece - in_piece).min(buffer.len() as u64))
                .unwrap_or(buffer.len());
            let read = file
                .read(&mut buffer[..want])
                .map_err(|e| format!("{}: {e}", path.display()))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            in_piece += read as u64;
            done += read as u64;
            if in_piece == piece {
                pieces.extend_from_slice(&hasher.finalize_reset());
                in_piece = 0;
                if let Ok(mut p) = progress.lock() {
                    p.done = done;
                }
            }
        }
    }
    if in_piece > 0 {
        pieces.extend_from_slice(&hasher.finalize_reset());
    }

    let name = request
        .source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "torrent".to_owned());
    let mut info = BTreeMap::new();
    info.insert(b"name".to_vec(), Bencode::Bytes(name.into_bytes()));
    info.insert(
        b"piece length".to_vec(),
        Bencode::Int(i64::try_from(piece).unwrap_or(i64::MAX)),
    );
    info.insert(b"pieces".to_vec(), Bencode::Bytes(pieces));
    if request.private {
        info.insert(b"private".to_vec(), Bencode::Int(1));
    }
    if !request.tag.trim().is_empty() {
        info.insert(
            b"source".to_vec(),
            Bencode::Bytes(request.tag.trim().as_bytes().to_vec()),
        );
    }
    if files.len() == 1 && files[0].0.as_os_str().is_empty() {
        info.insert(
            b"length".to_vec(),
            Bencode::Int(i64::try_from(files[0].1).unwrap_or(i64::MAX)),
        );
    } else {
        let list = files
            .iter()
            .map(|(relative, size)| {
                let path = relative
                    .components()
                    .map(|part| {
                        Bencode::Bytes(part.as_os_str().to_string_lossy().as_bytes().to_vec())
                    })
                    .collect();
                let mut file = BTreeMap::new();
                file.insert(
                    b"length".to_vec(),
                    Bencode::Int(i64::try_from(*size).unwrap_or(i64::MAX)),
                );
                file.insert(b"path".to_vec(), Bencode::List(path));
                Bencode::Dict(file)
            })
            .collect();
        info.insert(b"files".to_vec(), Bencode::List(list));
    }
    let info = Bencode::Dict(info);
    let mut info_bytes = Vec::new();
    info.encode(&mut info_bytes);
    let hash = hex(&Sha1::digest(&info_bytes));

    let mut top = BTreeMap::new();
    let tiers = tiers(&request.trackers);
    if let Some(first) = tiers.first().and_then(|tier| tier.first()) {
        top.insert(
            b"announce".to_vec(),
            Bencode::Bytes(first.as_bytes().to_vec()),
        );
    }
    if tiers.iter().map(Vec::len).sum::<usize>() > 1 {
        let list = tiers
            .iter()
            .map(|tier| {
                Bencode::List(
                    tier.iter()
                        .map(|url| Bencode::Bytes(url.as_bytes().to_vec()))
                        .collect(),
                )
            })
            .collect();
        top.insert(b"announce-list".to_vec(), Bencode::List(list));
    }
    if !request.comment.trim().is_empty() {
        top.insert(
            b"comment".to_vec(),
            Bencode::Bytes(request.comment.trim().as_bytes().to_vec()),
        );
    }
    top.insert(
        b"created by".to_vec(),
        Bencode::Bytes(
            concat!("Riptide ", env!("CARGO_PKG_VERSION"))
                .as_bytes()
                .to_vec(),
        ),
    );
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    top.insert(
        b"creation date".to_vec(),
        Bencode::Int(i64::try_from(seconds).unwrap_or(0)),
    );
    top.insert(b"info".to_vec(), info);
    let mut out = Vec::new();
    Bencode::Dict(top).encode(&mut out);
    if let Some(folder) = request.output.parent() {
        fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    fs::write(&request.output, out).map_err(|e| format!("{}: {e}", request.output.display()))?;
    if let Ok(mut p) = progress.lock() {
        p.done = total;
    }
    Ok(hash)
}
