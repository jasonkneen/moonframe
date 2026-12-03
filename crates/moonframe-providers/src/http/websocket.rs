//! `websocket { url, headers?, protocols?, tag?, timeout? }`: a websocket
//! to a host the provider may reach, checked as every request is: its
//! addresses public unless `local = true`, plain `ws://` only to this
//! machine and its network, `wss://` with certificates always verified.
//! It answers `{ id }` at once; then the provider hears, each as
//! `{ http = { id, tag, ... } }`:
//! - `{ websocket = "open", protocol? }` once it is open;
//! - `{ text }` or `{ base64 }` for each message;
//! - `{ done = true, code?, reason? }` when it closes, or `{ error }`.
//!
//! `ws_send { id, text | base64 }` sends a message; `cancel { id }` closes
//! it. Messages are at most 1 MiB each way, and at most 4 MiB wait to go
//! out: past that, `ws_send` is refused until some have. An open websocket takes one of
//! the provider's places for requests until it closes.

use {
    super::{Client, Reply, guard::Reach},
    base64::Engine as _,
    serde::Deserialize,
    serde_json::json,
    std::{
        collections::BTreeMap,
        io::{self, Read, Write},
        net::{SocketAddr, TcpStream},
        sync::{
            Arc, OnceLock, PoisonError,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        time::Duration,
    },
    tungstenite::{
        Message, WebSocket,
        client::IntoClientRequest as _,
        protocol::{CloseFrame, WebSocketConfig},
    },
};

/// Largest message, each way.
const MAX_MESSAGE: usize = 1024 * 1024;
/// Most bytes waiting to go out on one websocket.
const MAX_OUTGOING: usize = 4 * 1024 * 1024;
/// How long connecting and the handshake may take, by default and at most.
const OPENING: Duration = Duration::from_secs(15);
const MAX_OPENING: Duration = Duration::from_secs(60);
/// How often an open websocket looks for messages to send, and whether it
/// was cancelled.
const POLL: Duration = Duration::from_millis(100);
/// Most protocols a websocket may offer.
const MAX_PROTOCOLS: usize = 16;

/// A message the provider sends.
pub(crate) enum Outgoing {
    // keep-sorted start
    Binary(Vec<u8>),
    Text(String),
    // keep-sorted end
}

/// The way out of one websocket: its messages, and the bytes of them not
/// sent yet.
pub(crate) struct Out {
    sender: mpsc::Sender<Outgoing>,
    waiting: Arc<AtomicUsize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    protocols: Vec<String>,
    #[serde(default)]
    tag: Option<String>,
    /// Seconds for connecting and the handshake.
    #[serde(default)]
    timeout: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Send {
    id: u64,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    base64: Option<String>,
}

/// What an open websocket is, as asked.
struct Asked {
    url: url::Url,
    host: String,
    headers: Vec<(String, String)>,
    protocols: Vec<String>,
    timeout: Duration,
}

impl Client {
    pub(super) fn websocket(&mut self, args: &str) -> Result<String, String> {
        let open: Open = serde_json::from_str(args)
            .map_err(|error| format!("`websocket`'s arguments: {error}"))?;
        let url = url::Url::parse(&open.url).map_err(|error| format!("`url`: {error}"))?;
        if !matches!(url.scheme(), "ws" | "wss") {
            return Err("`url` must be a wss (or ws) address".to_owned());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("`url` may not carry a user name or password".to_owned());
        }
        let host = crate::host_name(&format!(
            "https://{}/",
            url.host_str().ok_or("`url` has no host")?
        ))?;
        self.allows(&host)?;
        let headers = super::request::headers(open.headers)?;
        if open.protocols.len() > MAX_PROTOCOLS
            || open.protocols.iter().any(|protocol| {
                protocol.is_empty()
                    || !protocol
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            })
        {
            return Err(format!(
                "`protocols` are up to {MAX_PROTOCOLS} names, without spaces or commas"
            ));
        }
        if open
            .tag
            .as_ref()
            .is_some_and(|tag| tag.len() > super::request::TAG_MOST)
        {
            return Err(format!(
                "`tag` is at most {} bytes",
                super::request::TAG_MOST
            ));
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
        let asked = Asked {
            url,
            host,
            headers,
            protocols: open.protocols,
            timeout,
        };
        let place = self.place()?;
        let (sender, sent) = mpsc::channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let reply = self.reply(
            open.tag,
            None,
            Some(Out {
                sender,
                waiting: waiting.clone(),
            }),
            None,
        );
        let id = reply.id;
        let reach = self.reach.clone();
        std::thread::Builder::new()
            .name("provider-websocket".to_owned())
            .spawn(move || {
                let _place = place;
                tracing::debug!(provider = %reach.provider, host = %asked.host, "websocket");
                match connect(&reach, &asked) {
                    Ok((socket, protocol)) => serve(socket, protocol, &sent, &waiting, &reply),
                    Err(error) => {
                        reply.end(json!({ "error": error }));
                    },
                }
            })
            .map_err(|error| format!("cannot open a websocket: {error}"))?;
        Ok(json!({ "id": id }).to_string())
    }

    pub(super) fn ws_send(&mut self, args: &str) -> Result<String, String> {
        let Send { id, text, base64 } = serde_json::from_str(args)
            .map_err(|error| format!("`ws_send`'s arguments: {error}"))?;
        let message = match (text, base64) {
            (Some(text), None) => Outgoing::Text(text),
            (None, Some(encoded)) => Outgoing::Binary(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|error| format!("`base64`: {error}"))?,
            ),
            _ => return Err("give `text` or `base64`".to_owned()),
        };
        let size = match &message {
            Outgoing::Text(text) => text.len(),
            Outgoing::Binary(bytes) => bytes.len(),
        };
        if size > MAX_MESSAGE {
            return Err(format!("a message is at most {MAX_MESSAGE} bytes"));
        }
        let jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let out = jobs
            .get(&id)
            .and_then(|job| job.outgoing.as_ref())
            .ok_or_else(|| format!("no websocket {id} is open"))?;
        out.waiting
            .try_update(Ordering::AcqRel, Ordering::Acquire, |waiting| {
                (waiting + size <= MAX_OUTGOING).then_some(waiting + size)
            })
            .map_err(|_| {
                format!(
                    "websocket {id} already has {MAX_OUTGOING} bytes waiting to go out; send again once they have"
                )
            })?;
        if out.sender.send(message).is_err() {
            out.waiting.fetch_sub(size, Ordering::AcqRel);
            return Err(format!("websocket {id} has closed"));
        }
        Ok(json!({}).to_string())
    }
}

/// A connection, as it is or in TLS.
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

/// TLS as ureq's requests have it: rustls with ring, and Mozilla's roots.
fn tls() -> Result<Arc<rustls::ClientConfig>, String> {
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

/// Connects to `asked`, checked, and opens the websocket; with the protocol
/// the server chose.
fn connect(reach: &Reach, asked: &Asked) -> Result<(WebSocket<Stream>, Option<String>), String> {
    let secure = asked.url.scheme() == "wss";
    let port = asked
        .url
        .port_or_known_default()
        .ok_or("`url` has no port")?;
    let name = asked
        .url
        .host_str()
        .ok_or("`url` has no host")?
        .trim_start_matches('[')
        .trim_end_matches(']');
    let addresses = reach.look_up(name, port, asked.timeout)?;
    if let Some(why) = addresses
        .iter()
        .find_map(|address| reach.refuses_address(&asked.host, address.ip(), secure))
    {
        return Err(format!("refused: {why}"));
    }
    let tcp = first_answering(&addresses, asked.timeout)?;
    tcp.set_read_timeout(Some(asked.timeout))
        .and_then(|()| tcp.set_write_timeout(Some(asked.timeout)))
        .map_err(|error| error.to_string())?;
    let stream = if secure {
        let server = rustls::pki_types::ServerName::try_from(name.to_owned())
            .map_err(|error| format!("`url`: {error}"))?;
        let connection = rustls::ClientConnection::new(tls()?, server)
            .map_err(|error| format!("TLS: {error}"))?;
        Stream::Tls(Box::new(rustls::StreamOwned::new(connection, tcp)))
    } else {
        Stream::Plain(tcp)
    };
    let mut request = asked
        .url
        .as_str()
        .into_client_request()
        .map_err(|error| format!("`url`: {error}"))?;
    for (name, value) in &asked.headers {
        let name = tungstenite::http::HeaderName::try_from(name.as_str())
            .map_err(|error| error.to_string())?;
        let value = tungstenite::http::HeaderValue::try_from(value.as_str())
            .map_err(|error| error.to_string())?;
        request.headers_mut().append(name, value);
    }
    if !asked.protocols.is_empty() {
        let offered = tungstenite::http::HeaderValue::try_from(asked.protocols.join(", "))
            .map_err(|error| error.to_string())?;
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", offered);
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let (socket, response) = tungstenite::client::client_with_config(request, stream, Some(config))
        .map_err(|error| match error {
            tungstenite::HandshakeError::Failure(error) => format!("the handshake failed: {error}"),
            tungstenite::HandshakeError::Interrupted(_) => "the handshake timed out".to_owned(),
        })?;
    socket
        .get_ref()
        .tcp()
        .set_read_timeout(Some(POLL))
        .map_err(|error| error.to_string())?;
    let protocol = response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    Ok((socket, protocol))
}

/// The first of `addresses` that answers, sharing `wait` between them.
fn first_answering(addresses: &[SocketAddr], wait: Duration) -> Result<TcpStream, String> {
    let share = wait / u32::try_from(addresses.len().max(1)).unwrap_or(u32::MAX);
    let mut last = String::from("no address");
    for address in addresses {
        match TcpStream::connect_timeout(address, share.max(Duration::from_millis(1))) {
            Ok(tcp) => return Ok(tcp),
            Err(error) => last = error.to_string(),
        }
    }
    Err(format!("cannot connect: {last}"))
}

/// Carries messages both ways until either side closes it, it is
/// cancelled, or the provider stops.
fn serve(
    mut socket: WebSocket<Stream>,
    protocol: Option<String>,
    sent: &mpsc::Receiver<Outgoing>,
    waiting: &AtomicUsize,
    reply: &Reply,
) {
    let mut opened = json!({ "websocket": "open" });
    if let Some(protocol) = protocol {
        opened["protocol"] = protocol.into();
    }
    if !reply.send(opened) {
        let _ = socket.close(None);
        return;
    }
    loop {
        if reply.over() {
            let _ = socket.close(None);
            let _ = socket.flush();
            return;
        }
        while let Ok(message) = sent.try_recv() {
            let (message, size) = match message {
                Outgoing::Text(text) => {
                    let size = text.len();
                    (Message::text(text), size)
                },
                Outgoing::Binary(bytes) => {
                    let size = bytes.len();
                    (Message::binary(bytes), size)
                },
            };
            waiting.fetch_sub(size, Ordering::AcqRel);
            if let Err(error) = socket.send(message) {
                reply.end(json!({ "error": format!("cannot send: {error}") }));
                return;
            }
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                reply.send(json!({ "text": text.as_str() }));
            },
            Ok(Message::Binary(bytes)) => {
                reply.send(json!({
                    "base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
                }));
            },
            Ok(Message::Close(frame)) => {
                let mut done = json!({ "done": true });
                if let Some(CloseFrame { code, reason }) = frame {
                    done["code"] = u16::from(code).into();
                    done["reason"] = reason.as_str().into();
                }
                reply.end(done);
                // Lets the close it answers with go out.
                let _ = socket.flush();
                return;
            },
            Ok(_) => {},
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                // Pongs to the server's pings go out here.
                let _ = socket.flush();
            },
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                reply.end(json!({ "done": true }));
                return;
            },
            Err(error) => {
                reply.end(json!({ "error": error.to_string() }));
                return;
            },
        }
    }
}
