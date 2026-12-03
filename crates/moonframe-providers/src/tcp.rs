//! The `tcp` capability: raw and TLS client sockets for wasm providers,
//! through `host_call("tcp", method, args)`.
//!
//! - `connect { host, port, tls?, lines?, tag?, timeout? }` answers `{ id }`
//!   at once and connects on a thread of its own. Every resolved IP is checked
//!   before connecting (no DNS rebinding): public addresses only unless
//!   `[tcp] local = true`, and TLS with verified certificates unless
//!   `tls = false` (which requires `[tcp] plaintext = true` for public
//!   addresses). Events arrive at `receive` as `{ tcp = { id, tag?, ... } }`:
//!   - `{ event = "open" }` once connected;
//!   - `{ event = "data", base64 }` (default) or `{ event = "line", line }`
//!     (when `lines = true`) as data arrives;
//!   - `{ event = "close" }` on clean EOF, or `{ error }`.
//! - `send { id, text | base64 }` writes bytes on an open connection.
//! - `close { id }` closes a connection and stops its thread.

use {
    crate::{Data, Message, TcpAccess},
    base64::Engine as _,
    serde::Deserialize,
    serde_json::{Value, json},
    std::{
        collections::BTreeMap,
        io::{self, Read, Write},
        net::{IpAddr, Shutdown, SocketAddr, TcpStream},
        sync::{
            Arc, Condvar, Mutex, OnceLock, PoisonError,
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    },
};

/// Open TCP connections one provider may hold at once.
pub(crate) const MAX_IN_FLIGHT: usize = 8;
/// Concurrent DNS lookup threads one provider may have running at once.
const MAX_LOOKUPS: usize = MAX_IN_FLIGHT;
/// Bytes of incoming answers that may wait for a provider to take them.
pub(crate) const MAX_QUEUED: usize = 16 * 1024 * 1024;
/// Largest single `send` payload.
const MAX_MESSAGE: usize = 1024 * 1024;
/// Most outgoing bytes waiting to be written on one socket.
const MAX_OUTGOING: usize = 4 * 1024 * 1024;
/// Most queued outgoing messages waiting to be written on one socket.
const MAX_OUTGOING_MESSAGES: usize = 1024;
/// Largest raw chunk delivered per event in binary mode.
const MAX_CHUNK: usize = 64 * 1024;
/// Largest single line delivered when `lines = true`.
const MAX_LINE: usize = 1024 * 1024;
/// Longest JSON arguments accepted (base64 of MAX_MESSAGE + overhead).
const MAX_ARGS: usize = MAX_MESSAGE / 3 * 4 + 64 * 1024;
/// Default and maximum connect/handshake timeouts.
const OPENING: Duration = Duration::from_secs(15);
const MAX_OPENING: Duration = Duration::from_secs(60);
/// Poll interval for outgoing writes, cancel checks, and queue space.
const POLL: Duration = Duration::from_millis(50);
/// Maximum length of a caller-supplied `tag`.
const TAG_MOST: usize = 256;

/// One provider's TCP client.
pub(crate) struct Client {
    reach: Arc<Reach>,
    inbox: mpsc::Sender<Message>,
    in_flight: Arc<AtomicUsize>,
    next: u64,
    stop: Arc<AtomicBool>,
    jobs: Jobs,
    queued: Arc<Queued>,
}

struct Reach {
    provider: String,
    access: TcpAccess,
    public: fn(IpAddr) -> bool,
    lookups: Arc<AtomicUsize>,
    #[cfg(test)]
    names: BTreeMap<String, Vec<IpAddr>>,
}

struct LookupSlot(Arc<AtomicUsize>);

impl Drop for LookupSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Reach {
    fn refuses_address(&self, host: &str, ip: IpAddr, tls: bool) -> Option<String> {
        if !(self.public)(ip) && !self.access.local {
            return Some(format!(
                "`{host}` is on this machine or a private network; `[tcp] local = true` allows that"
            ));
        }
        if !tls && moonframe_core::public_address(ip) && !self.access.plaintext {
            return Some(format!(
                "`{host}` is on the internet: use `tls = true`, or allow unencrypted TCP with `[tcp] plaintext = true`"
            ));
        }
        None
    }

    fn look_up(
        &self,
        name: &str,
        port: u16,
        wait: Duration,
        reply: &Reply,
    ) -> Result<Vec<SocketAddr>, String> {
        if reply.over() {
            return Err("cancelled".to_owned());
        }
        #[cfg(test)]
        if let Some(addresses) = self.names.get(name) {
            return Ok(addresses
                .iter()
                .map(|ip| SocketAddr::new(*ip, port))
                .collect());
        }
        self.lookups
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_LOOKUPS).then_some(n + 1)
            })
            .map_err(|_| format!("{MAX_LOOKUPS} DNS lookups are already in progress"))?;
        let slot = LookupSlot(self.lookups.clone());
        let (found, find) = mpsc::channel();
        let target = (name.to_owned(), port);
        std::thread::Builder::new()
            .name("provider-tcp-lookup".to_owned())
            .spawn(move || {
                // Keep the slot until DNS resolution finishes, even if the caller cancels.
                let _slot = slot;
                let addresses = std::net::ToSocketAddrs::to_socket_addrs(&target)
                    .map(Iterator::collect::<Vec<_>>);
                let _ = found.send(addresses);
            })
            .map_err(|error| format!("cannot look `{name}` up: {error}"))?;
        let deadline = Instant::now() + wait;
        loop {
            if reply.over() {
                return Err("cancelled".to_owned());
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(format!("looking `{name}` up timed out"));
            };
            match find.recv_timeout(remaining.min(POLL)) {
                Ok(Ok(addresses)) if !addresses.is_empty() => return Ok(addresses),
                Ok(Ok(_)) => return Err(format!("`{name}` has no address")),
                Ok(Err(error)) => return Err(format!("cannot look `{name}` up: {error}")),
                Err(mpsc::RecvTimeoutError::Timeout) => {},
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(format!("looking `{name}` up stopped"));
                },
            }
        }
    }
}

struct Queued {
    bytes: Mutex<usize>,
    room: Condvar,
    most: usize,
}

impl Queued {
    fn new(most: usize) -> Self {
        Self {
            bytes: Mutex::new(0),
            room: Condvar::new(),
            most,
        }
    }
}

type Jobs = Arc<Mutex<BTreeMap<u64, Job>>>;

struct Job {
    cancelled: Arc<AtomicBool>,
    outgoing: Out,
    socket: Arc<Mutex<Option<TcpStream>>>,
}

struct Out {
    sender: mpsc::SyncSender<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
}

struct Reply {
    id: u64,
    tag: Option<String>,
    inbox: mpsc::Sender<Message>,
    stop: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    jobs: Jobs,
    queued: Arc<Queued>,
}

impl Reply {
    fn over(&self) -> bool {
        self.stop.load(Ordering::SeqCst) || self.cancelled.load(Ordering::SeqCst)
    }

    fn send(&self, mut answer: Value) -> bool {
        if self.over() {
            return false;
        }
        answer["id"] = self.id.into();
        if let Some(tag) = &self.tag {
            answer["tag"] = tag.clone().into();
        }
        let data = crate::from_json(&json!({ "tcp": answer })).unwrap_or_else(|error| {
            Data::map([(
                "tcp".to_owned(),
                Data::map([
                    ("id".to_owned(), Data::Integer(self.id as i64)),
                    ("error".to_owned(), Data::from(error.to_string())),
                ]),
            )])
        });
        let size = crate::json::json(&data).to_string().len();
        let mut bytes = self
            .queued
            .bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while *bytes > 0 && bytes.saturating_add(size) > self.queued.most {
            if self.over() {
                return false;
            }
            bytes = self
                .queued
                .room
                .wait_timeout(bytes, POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *bytes += size;
        drop(bytes);
        self.inbox
            .send(Message {
                from: String::new(),
                data,
                origin: None,
            })
            .is_ok()
    }

    fn end(&self, answer: Value) -> bool {
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
        self.send(answer)
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        for (_, job) in
            std::mem::take(&mut *self.jobs.lock().unwrap_or_else(PoisonError::into_inner))
        {
            job.cancelled.store(true, Ordering::SeqCst);
            if let Some(stream) = job
                .socket
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
            {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connect {
    host: String,
    port: u16,
    #[serde(default = "default_true")]
    tls: bool,
    #[serde(default)]
    lines: bool,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    timeout: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendArgs {
    id: u64,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    base64: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseArgs {
    id: u64,
}

struct Asked {
    host: String,
    lookup_name: String,
    port: u16,
    tls: bool,
    lines: bool,
    timeout: Duration,
}

impl Client {
    pub(crate) fn new(
        provider: &str,
        access: TcpAccess,
        inbox: mpsc::Sender<Message>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self::with_reach(
            Reach {
                provider: provider.to_owned(),
                access,
                public: moonframe_core::public_address,
                lookups: Arc::default(),
                #[cfg(test)]
                names: BTreeMap::new(),
            },
            inbox,
            stop,
        )
    }

    fn with_reach(reach: Reach, inbox: mpsc::Sender<Message>, stop: Arc<AtomicBool>) -> Self {
        Self {
            reach: Arc::new(reach),
            inbox,
            in_flight: Arc::default(),
            next: 0,
            stop,
            jobs: Jobs::default(),
            queued: Arc::new(Queued::new(MAX_QUEUED)),
        }
    }

    pub(crate) fn taken(&self, size: usize) {
        let mut bytes = self
            .queued
            .bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *bytes = bytes.saturating_sub(size);
        self.queued.room.notify_all();
    }

    /// `host_call("tcp", method, args)`.
    pub(crate) fn call(&mut self, method: &str, args: &str) -> Result<String, String> {
        if args.len() > MAX_ARGS {
            return Err(format!("tcp's arguments exceed {MAX_ARGS} bytes"));
        }
        match method {
            "close" => self.close(args),
            "connect" => self.connect(args),
            "send" => self.send(args),
            other => Err(format!(
                "`tcp` has no method `{other}`; it has `connect`, `send` and `close`"
            )),
        }
    }

    fn place(&self) -> Result<Place, String> {
        self.in_flight
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_IN_FLIGHT).then_some(n + 1)
            })
            .map_err(|_| format!("{MAX_IN_FLIGHT} tcp connections are already open"))?;
        Ok(Place(self.in_flight.clone()))
    }

    fn connect(&mut self, args: &str) -> Result<String, String> {
        let open: Connect = serde_json::from_str(args)
            .map_err(|error| format!("`connect`'s arguments: {error}"))?;
        let host = crate::host_name(&open.host)?;
        if !self.reach.access.covers_host(&host) {
            return Err(format!(
                "`{host}` is not among the hosts this provider may reach: list it in `[tcp] hosts`"
            ));
        }
        if !self.reach.access.allows_port(open.port) {
            return Err(format!(
                "port {} is not allowed by `[tcp] ports`",
                open.port
            ));
        }
        if open.tag.as_ref().is_some_and(|tag| tag.len() > TAG_MOST) {
            return Err(format!("`tag` is at most {TAG_MOST} bytes"));
        }
        let timeout = match open.timeout {
            None => OPENING,
            Some(seconds) if seconds >= 1.0 && seconds <= MAX_OPENING.as_secs_f64() => {
                Duration::from_secs_f64(seconds)
            },
            Some(_) => {
                return Err(format!(
                    "`timeout` is 1 to {} seconds",
                    MAX_OPENING.as_secs()
                ));
            },
        };
        let lookup_name = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let asked = Asked {
            host,
            lookup_name,
            port: open.port,
            tls: open.tls,
            lines: open.lines,
            timeout,
        };
        let place = self.place()?;
        let (sender, sent) = mpsc::sync_channel(MAX_OUTGOING_MESSAGES);
        let waiting = Arc::new(AtomicUsize::new(0));
        let socket_handle: Arc<Mutex<Option<TcpStream>>> = Arc::default();
        self.next += 1;
        let id = self.next;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, Job {
                cancelled: cancelled.clone(),
                outgoing: Out {
                    sender,
                    waiting: waiting.clone(),
                },
                socket: socket_handle.clone(),
            });
        let reply = Reply {
            id,
            tag: open.tag,
            inbox: self.inbox.clone(),
            stop: self.stop.clone(),
            cancelled,
            jobs: self.jobs.clone(),
            queued: self.queued.clone(),
        };
        let reach = self.reach.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("provider-tcp".to_owned())
            .spawn(move || {
                let _place = place;
                tracing::debug!(
                    provider = %reach.provider,
                    host = %asked.host,
                    port = asked.port,
                    tls = asked.tls,
                    "tcp connect"
                );
                match dial(&reach, &asked, &socket_handle, &reply) {
                    Ok(stream) => serve(stream, asked.lines, &sent, &waiting, &reply),
                    Err(error) => {
                        reply.end(json!({ "error": error }));
                    },
                }
            })
        {
            self.jobs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            return Err(format!("cannot open a tcp connection: {error}"));
        }
        Ok(json!({ "id": id }).to_string())
    }

    fn send(&mut self, args: &str) -> Result<String, String> {
        let SendArgs { id, text, base64 } =
            serde_json::from_str(args).map_err(|error| format!("`send`'s arguments: {error}"))?;
        let bytes = match (text, base64) {
            (Some(text), None) => text.into_bytes(),
            (None, Some(encoded)) => base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|error| format!("`base64`: {error}"))?,
            _ => return Err("give `text` or `base64`".to_owned()),
        };
        let size = bytes.len();
        if size == 0 {
            return Err("cannot send an empty payload".to_owned());
        }
        if size > MAX_MESSAGE {
            return Err(format!("a message is at most {MAX_MESSAGE} bytes"));
        }
        let jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let out = jobs
            .get(&id)
            .map(|job| &job.outgoing)
            .ok_or_else(|| format!("no tcp connection {id} is open"))?;
        out.waiting
            .try_update(Ordering::AcqRel, Ordering::Acquire, |waiting| {
                (waiting + size <= MAX_OUTGOING).then_some(waiting + size)
            })
            .map_err(|_| {
                format!(
                    "tcp connection {id} already has {MAX_OUTGOING} bytes waiting to go out; send again once they have"
                )
            })?;
        match out.sender.try_send(bytes) {
            Ok(()) => Ok(json!({}).to_string()),
            Err(mpsc::TrySendError::Full(_)) => {
                out.waiting.fetch_sub(size, Ordering::AcqRel);
                Err(format!(
                    "tcp connection {id} already has {MAX_OUTGOING_MESSAGES} messages waiting to go out"
                ))
            },
            Err(mpsc::TrySendError::Disconnected(_)) => {
                out.waiting.fetch_sub(size, Ordering::AcqRel);
                Err(format!("tcp connection {id} has closed"))
            },
        }
    }

    fn close(&mut self, args: &str) -> Result<String, String> {
        let CloseArgs { id } =
            serde_json::from_str(args).map_err(|error| format!("`close`'s arguments: {error}"))?;
        let job = self
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
        if let Some(job) = job.as_ref() {
            job.cancelled.store(true, Ordering::SeqCst);
            if let Some(stream) = job
                .socket
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
            {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
        Ok(json!({ "closed": job.is_some() }).to_string())
    }
}

enum Stream {
    // keep-sorted start
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
    // keep-sorted end
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(tcp) => tcp,
            Self::Tls(tls) => tls.get_ref(),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.read(buf),
            Self::Tls(tls) => tls.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.write(buf),
            Self::Tls(tls) => tls.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(tcp) => tcp.flush(),
            Self::Tls(tls) => tls.flush(),
        }
    }
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, String> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map(|config| Arc::new(config.with_root_certificates(roots).with_no_client_auth()))
            .map_err(|error| format!("TLS: {error}"))
        })
        .clone()
}

fn first_answering(
    addresses: &[SocketAddr],
    wait: Duration,
    reply: &Reply,
) -> Result<TcpStream, String> {
    let share = wait / u32::try_from(addresses.len().max(1)).unwrap_or(u32::MAX);
    let mut last = String::from("no address");
    for address in addresses {
        if reply.over() {
            return Err("cancelled".to_owned());
        }
        match TcpStream::connect_timeout(address, share.max(Duration::from_millis(1))) {
            Ok(tcp) => return Ok(tcp),
            Err(error) => last = error.to_string(),
        }
    }
    Err(format!("cannot connect: {last}"))
}

fn dial(
    reach: &Reach,
    asked: &Asked,
    socket_handle: &Arc<Mutex<Option<TcpStream>>>,
    reply: &Reply,
) -> Result<Stream, String> {
    if reply.over() {
        return Err("cancelled".to_owned());
    }
    let addresses = reach.look_up(&asked.lookup_name, asked.port, asked.timeout, reply)?;
    if reply.over() {
        return Err("cancelled".to_owned());
    }
    if let Some(why) = addresses
        .iter()
        .find_map(|address| reach.refuses_address(&asked.host, address.ip(), asked.tls))
    {
        return Err(format!("refused: {why}"));
    }
    let tcp = first_answering(&addresses, asked.timeout, reply)?;
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(asked.timeout))
        .and_then(|()| tcp.set_write_timeout(Some(asked.timeout)))
        .map_err(|error| error.to_string())?;
    // Publish the socket handle and check cancellation under the same mutex so
    // a concurrent `close` cannot miss shutting down a freshly opened socket.
    {
        let mut slot = socket_handle.lock().unwrap_or_else(PoisonError::into_inner);
        if reply.over() {
            let _ = tcp.shutdown(Shutdown::Both);
            return Err("cancelled".to_owned());
        }
        if let Ok(cloned) = tcp.try_clone() {
            *slot = Some(cloned);
        }
    }
    let mut stream = if asked.tls {
        let server = rustls::pki_types::ServerName::try_from(asked.lookup_name.clone())
            .map_err(|error| format!("`host`: {error}"))?;
        let connection = rustls::ClientConnection::new(tls_config()?, server)
            .map_err(|error| format!("TLS: {error}"))?;
        let mut tls = rustls::StreamOwned::new(connection, tcp);
        if reply.over() {
            let _ = tls.get_ref().shutdown(Shutdown::Both);
            return Err("cancelled".to_owned());
        }
        // Complete the TLS handshake within `asked.timeout` before reporting open.
        tls.flush()
            .map_err(|error| format!("TLS handshake: {error}"))?;
        while tls.conn.is_handshaking() {
            if reply.over() {
                let _ = tls.get_ref().shutdown(Shutdown::Both);
                return Err("cancelled".to_owned());
            }
            tls.conn
                .complete_io(&mut tls.sock)
                .map_err(|error| format!("TLS handshake: {error}"))?;
        }
        Stream::Tls(Box::new(tls))
    } else {
        Stream::Plain(tcp)
    };
    if reply.over() {
        let _ = stream.tcp().shutdown(Shutdown::Both);
        return Err("cancelled".to_owned());
    }
    stream
        .tcp()
        .set_read_timeout(Some(POLL))
        .map_err(|error| error.to_string())?;
    let _ = stream.flush();
    Ok(stream)
}

fn serve(
    mut stream: Stream,
    lines: bool,
    sent: &mpsc::Receiver<Vec<u8>>,
    waiting: &AtomicUsize,
    reply: &Reply,
) {
    if !reply.send(json!({ "event": "open" })) {
        let _ = stream.tcp().shutdown(Shutdown::Both);
        return;
    }
    let mut buffer = vec![0u8; MAX_CHUNK];
    let mut line_buf: Vec<u8> = Vec::new();
    loop {
        if reply.over() {
            let _ = stream.tcp().shutdown(Shutdown::Both);
            return;
        }
        while let Ok(bytes) = sent.try_recv() {
            waiting.fetch_sub(bytes.len(), Ordering::AcqRel);
            if let Err(error) = stream.write_all(&bytes).and_then(|()| stream.flush()) {
                reply.end(json!({ "error": format!("cannot send: {error}") }));
                return;
            }
        }
        match stream.read(&mut buffer) {
            Ok(0) => {
                if lines && !line_buf.is_empty() {
                    if line_buf.ends_with(b"\r") {
                        line_buf.pop();
                    }
                    let line = String::from_utf8_lossy(&line_buf).into_owned();
                    reply.send(json!({ "event": "line", "line": line }));
                }
                reply.end(json!({ "event": "close" }));
                return;
            },
            Ok(read) if lines => {
                if !deliver_lines(&mut line_buf, &buffer[..read], reply) {
                    let _ = stream.tcp().shutdown(Shutdown::Both);
                    return;
                }
            },
            Ok(read) => {
                let encoded = base64::engine::general_purpose::STANDARD.encode(&buffer[..read]);
                if !reply.send(json!({ "event": "data", "base64": encoded })) {
                    let _ = stream.tcp().shutdown(Shutdown::Both);
                    return;
                }
            },
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {},
            Err(error) if reply.over() => {
                let _ = error;
                return;
            },
            Err(error) => {
                reply.end(json!({ "error": error.to_string() }));
                return;
            },
        }
    }
}

fn deliver_lines(line_buf: &mut Vec<u8>, chunk: &[u8], reply: &Reply) -> bool {
    for &byte in chunk {
        if byte == b'\n' {
            if line_buf.ends_with(b"\r") {
                line_buf.pop();
            }
            let line = String::from_utf8_lossy(line_buf).into_owned();
            line_buf.clear();
            if !reply.send(json!({ "event": "line", "line": line })) {
                return false;
            }
        } else {
            if line_buf.len() >= MAX_LINE {
                reply.end(json!({ "error": format!("a line exceeded {MAX_LINE} bytes") }));
                return false;
            }
            line_buf.push(byte);
        }
    }
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {super::*, std::net::TcpListener};

    fn call(client: &mut Client, method: &str, args: Value) -> Result<Value, String> {
        client
            .call(method, &args.to_string())
            .map(|text| serde_json::from_str(&text).unwrap())
    }

    fn next(rx: &mpsc::Receiver<Message>, client: &Client) -> Value {
        let message = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let text = crate::json::json(&message.data).to_string();
        client.taken(text.len());
        serde_json::from_str(&text).unwrap()
    }

    fn echo_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = stream.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        if stream.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        port
    }

    #[test]
    fn raw_and_line_tcp_echo_work_over_local_socket() {
        let port = echo_server();
        let (tx, rx) = mpsc::channel();
        let mut client = Client::new(
            "test",
            TcpAccess {
                hosts: vec!["127.0.0.1".to_owned()],
                ports: vec![port],
                local: true,
                plaintext: false,
            },
            tx,
            Arc::default(),
        );

        let opened = call(
            &mut client,
            "connect",
            json!({ "host": "127.0.0.1", "port": port, "tls": false, "tag": "raw" }),
        )
        .unwrap();
        let id = opened["id"].as_u64().unwrap();
        assert_eq!(next(&rx, &client)["tcp"]["event"], "open");

        assert!(
            call(&mut client, "send", json!({ "id": id, "text": "" })).is_err(),
            "empty send must be refused"
        );
        call(&mut client, "send", json!({ "id": id, "text": "hello" })).unwrap();
        let reply = next(&rx, &client);
        assert_eq!(reply["tcp"]["event"], "data");
        assert_eq!(reply["tcp"]["tag"], "raw");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(reply["tcp"]["base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(bytes, b"hello");

        let closed = call(&mut client, "close", json!({ "id": id })).unwrap();
        assert_eq!(closed["closed"], true);

        // Line mode
        let opened = call(
            &mut client,
            "connect",
            json!({ "host": "127.0.0.1", "port": port, "tls": false, "lines": true }),
        )
        .unwrap();
        let id2 = opened["id"].as_u64().unwrap();
        assert_eq!(next(&rx, &client)["tcp"]["event"], "open");
        call(
            &mut client,
            "send",
            json!({ "id": id2, "text": "one\r\ntwo\n" }),
        )
        .unwrap();
        assert_eq!(next(&rx, &client)["tcp"]["line"], "one");
        assert_eq!(next(&rx, &client)["tcp"]["line"], "two");
        call(&mut client, "close", json!({ "id": id2 })).unwrap();
    }

    #[test]
    fn policy_refuses_unlisted_host_port_private_and_public_plaintext() {
        let port = echo_server();
        let (tx, rx) = mpsc::channel();
        let mut client = Client::with_reach(
            Reach {
                provider: "test".to_owned(),
                access: TcpAccess {
                    hosts: vec!["127.0.0.1".to_owned(), "pub.example.org".to_owned()],
                    ports: vec![port],
                    local: false,
                    plaintext: false,
                },
                public: moonframe_core::public_address,
                lookups: Arc::default(),
                names: BTreeMap::from([("pub.example.org".to_owned(), vec![IpAddr::from([
                    93, 184, 216, 34,
                ])])]),
            },
            tx,
            Arc::default(),
        );

        // Unlisted host
        assert!(
            call(
                &mut client,
                "connect",
                json!({ "host": "other.example.org", "port": port })
            )
            .is_err()
        );
        // Unlisted port
        assert!(
            call(
                &mut client,
                "connect",
                json!({ "host": "127.0.0.1", "port": port + 1 })
            )
            .is_err()
        );
        // Local refused without local = true
        call(
            &mut client,
            "connect",
            json!({ "host": "127.0.0.1", "port": port, "tls": false }),
        )
        .unwrap();
        let err = next(&rx, &client);
        assert!(
            err["tcp"]["error"]
                .as_str()
                .unwrap()
                .contains("local = true"),
            "{err}"
        );
        // Public plaintext refused without plaintext = true
        call(
            &mut client,
            "connect",
            json!({ "host": "pub.example.org", "port": port, "tls": false }),
        )
        .unwrap();
        let err = next(&rx, &client);
        assert!(
            err["tcp"]["error"]
                .as_str()
                .unwrap()
                .contains("plaintext = true"),
            "{err}"
        );
    }
}
