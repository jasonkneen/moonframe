//! The `http` capability: a wasm provider's requests to the hosts it may
//! reach (http_access.rs), through `host_call("http", method, args)`.
//!
//! - `fetch` makes the request and answers with the response, holding the
//!   provider until then (20 seconds by default, 30 at most).
//! - `send` answers at once with `{ "id": n }` and makes the request on a
//!   thread of its own: the response comes to the provider's `receive` as
//!   `{ "http": { "id": n, "tag", "status", ... } }`, or with `error`. Its
//!   time runs to 5 minutes, for a long poll (a chat server's events).
//! - `stream` is `send` for a body that keeps coming (server-sent events,
//!   lines of JSON): each piece arrives as it comes (stream.rs), for up to
//!   an hour.
//! - `websocket` opens a websocket, `ws_send` sends on it (websocket.rs).
//! - `cancel { id }` stops a `send`, a `stream` or a websocket: nothing
//!   more of it reaches the provider.
//!
//! A provider has at most [`MAX_IN_FLIGHT`] requests and websockets going
//! at once, and at most [`MAX_QUEUED`] bytes of answers waiting for it to
//! take them: past that, what brings them waits, so a provider that sends
//! faster than it reads cannot fill the app's memory. No
//! cookies are kept, no proxy of the system's is used, certificates are
//! always verified (rustls, with Mozilla's roots: webpki-roots), and a redirect
//! drops `Authorization`. Logs name the provider, the method and the host,
//! never a path, a header, or a body.

// keep-sorted start
mod guard;
mod request;
mod stream;
mod websocket;
// keep-sorted end

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;

use {
    crate::{Data, Message},
    guard::{Guard, Reach, Refused},
    request::{Answer, MAX_RESPONSE, Request, Timeouts},
    serde_json::{Value, json},
    std::{
        collections::BTreeMap,
        sync::{
            Arc, Condvar, Mutex, PoisonError,
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc,
        },
        time::Duration,
    },
    ureq::{Agent, config::Config, unversioned::transport::DefaultConnector},
};

/// Requests one provider may have going at once.
pub(crate) const MAX_IN_FLIGHT: usize = 8;
/// Threads of a provider's `send`s and `stream`s still running, cancelled
/// ones among them: where a cancelled read cannot be cut short (Windows),
/// its thread runs on to the server's next byte or its timeout, and a
/// provider that cancels and starts again cannot pile them up past this.
pub(crate) const MAX_RUNNING: usize = 4 * MAX_IN_FLIGHT;
/// Largest response head (status line and headers) read.
const MAX_HEAD: usize = 64 * 1024;
/// Bytes of answers that may wait for a provider to take them.
pub(crate) const MAX_QUEUED: usize = 16 * 1024 * 1024;
/// Longest the arguments may be: a body at its largest, as base64.
const MAX_ARGS: usize = request::MAX_BODY / 3 * 4 + 64 * 1024;
/// Redirects followed, each checked as the first request was.
const MAX_REDIRECTS: u32 = 5;
/// How often a held `fetch` looks whether its provider is stopping.
const POLL: Duration = Duration::from_millis(100);

/// One provider's requests.
pub(crate) struct Client {
    reach: Arc<Reach>,
    agent: Agent,
    /// Where `send`'s answers go: this instance's own messages, never a
    /// newer or older build's.
    inbox: mpsc::Sender<Message>,
    in_flight: Arc<AtomicUsize>,
    /// Threads of `send`s and `stream`s still running ([`MAX_RUNNING`]).
    running: Arc<AtomicUsize>,
    next: u64,
    stop: Arc<AtomicBool>,
    max_response: usize,
    /// What is going, by id: what `cancel` and `ws_send` reach.
    jobs: Jobs,
    queued: Arc<Queued>,
}

/// Answers handed to the provider and not taken yet, in bytes as it reads
/// them.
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

/// The requests and websockets going, by id.
type Jobs = Arc<Mutex<BTreeMap<u64, Job>>>;

/// One going: whether it was cancelled, the agent of its own a `send` or
/// a `stream` runs on (which `cancel` shuts down, so a read waiting on a
/// quiet server ends at once), and a websocket's way out.
struct Job {
    cancelled: Arc<AtomicBool>,
    agent: Option<Agent>,
    outgoing: Option<websocket::Out>,
    /// A `send`'s or a `stream`'s place among the provider's requests,
    /// given back as the job is forgotten: at its end, or at once when it
    /// is cancelled, even where the system cannot cut its read short
    /// (Windows), whose thread then ends by itself at the server's next
    /// byte or its timeout. Held for that alone.
    _place: Option<Place>,
}

/// How the answers to one `send`, `stream` or websocket reach the
/// provider: as the app's own messages, `{ http = { id, tag, ... } }`,
/// until it is cancelled or the provider stops. It forgets its job as it
/// drops.
pub(crate) struct Reply {
    id: u64,
    tag: Option<String>,
    inbox: mpsc::Sender<Message>,
    stop: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    jobs: Jobs,
    queued: Arc<Queued>,
}

impl Reply {
    /// Whether nothing more of it is wanted.
    fn over(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.cancelled.load(Ordering::Relaxed)
    }

    /// Hands the provider `answer`, with the id and tag; false once nothing
    /// more is wanted.
    fn send(&self, mut answer: Value) -> bool {
        if self.over() {
            return false;
        }
        answer["id"] = self.id.into();
        if let Some(tag) = &self.tag {
            answer["tag"] = tag.clone().into();
        }
        let data = crate::from_json(&json!({ "http": answer })).unwrap_or_else(|error| {
            Data::map([(
                "http".to_owned(),
                Data::map([
                    ("id".to_owned(), Data::Integer(self.id as i64)),
                    ("error".to_owned(), Data::from(error.to_string())),
                ]),
            )])
        });
        // Measured as the provider will read it (wasm.rs), which gives the
        // room back as it does.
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
        // The app's own message (no mod's name), as only the host sends these.
        self.inbox
            .send(Message {
                from: String::new(),
                data,
                origin: None,
            })
            .is_ok()
    }
}

impl Drop for Client {
    /// The provider stopped: what it has going ends now, not when its
    /// servers next answer.
    fn drop(&mut self) {
        for (_, job) in
            std::mem::take(&mut *self.jobs.lock().unwrap_or_else(PoisonError::into_inner))
        {
            job.cancelled.store(true, Ordering::Relaxed);
            if let Some(agent) = job.agent {
                agent.shutdown();
            }
        }
    }
}

impl Reply {
    /// Hands the provider its last `answer`, having first forgotten the
    /// job, so nothing can reach it once the provider hears it ended.
    fn end(&self, answer: Value) -> bool {
        let job = self
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
        // Its place is held until the answer is handed over, which may wait
        // for room: so at most [`MAX_IN_FLIGHT`] ever hold an answer the
        // provider has not taken.
        let sent = self.send(answer);
        drop(job);
        sent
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

impl Client {
    pub(crate) fn new(
        provider: &str,
        folder: &std::path::Path,
        access: crate::HttpAccess,
        grants: crate::HttpGrants,
        inbox: mpsc::Sender<Message>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self::with_reach(
            Reach {
                provider: provider.to_owned(),
                folder: folder.to_owned(),
                access,
                grants,
                public: moonframe_core::public_address,
                #[cfg(test)]
                names: BTreeMap::new(),
            },
            inbox,
            stop,
        )
    }

    fn with_reach(reach: Reach, inbox: mpsc::Sender<Message>, stop: Arc<AtomicBool>) -> Self {
        let reach = Arc::new(reach);
        let agent = agent(&reach);
        Self {
            reach,
            agent,
            inbox,
            in_flight: Arc::default(),
            running: Arc::default(),
            next: 0,
            stop,
            max_response: MAX_RESPONSE,
            jobs: Jobs::default(),
            queued: Arc::new(Queued::new(MAX_QUEUED)),
        }
    }

    /// An agent of the provider's own, with no connection shared: for a
    /// request `cancel` may cut short.
    fn own_agent(&self) -> Agent {
        agent(&self.reach)
    }

    /// The provider took an answer of `size` bytes: room for the next.
    pub(crate) fn taken(&self, size: usize) {
        let mut bytes = self
            .queued
            .bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *bytes = bytes.saturating_sub(size);
        self.queued.room.notify_all();
    }

    /// `host_call("http", method, args)`.
    pub(crate) fn call(&mut self, method: &str, args: &str) -> Result<String, String> {
        if args.len() > MAX_ARGS {
            return Err(format!("http's arguments exceed {MAX_ARGS} bytes"));
        }
        match method {
            "cancel" => self.cancel(args),
            "fetch" => self.fetch(args),
            "send" => self.send(args),
            "stream" => self.stream(args),
            "websocket" => self.websocket(args),
            "ws_send" => self.ws_send(args),
            other => Err(format!(
                "`http` has no method `{other}`; it has `fetch`, `send`, `stream`, `websocket`, `ws_send` and `cancel`"
            )),
        }
    }

    /// A new id, and the [`Reply`] its answers go through.
    fn reply(
        &mut self,
        tag: Option<String>,
        agent: Option<Agent>,
        outgoing: Option<websocket::Out>,
        place: Option<Place>,
    ) -> Reply {
        self.next += 1;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(self.next, Job {
                cancelled: cancelled.clone(),
                agent,
                outgoing,
                _place: place,
            });
        Reply {
            id: self.next,
            tag,
            inbox: self.inbox.clone(),
            stop: self.stop.clone(),
            cancelled,
            jobs: self.jobs.clone(),
            queued: self.queued.clone(),
        }
    }

    /// `cancel { id }`: answers `{ cancelled }`, false when nothing of
    /// that id is going.
    fn cancel(&mut self, args: &str) -> Result<String, String> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Cancel {
            id: u64,
        }
        let Cancel { id } =
            serde_json::from_str(args).map_err(|error| format!("`cancel`'s arguments: {error}"))?;
        let job = self
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
        if let Some(job) = job.as_ref() {
            job.cancelled.store(true, Ordering::Relaxed);
            if let Some(agent) = &job.agent {
                agent.clone().shutdown();
            }
        }
        Ok(json!({ "cancelled": job.is_some() }).to_string())
    }

    fn check(&self, args: &str, timeouts: Timeouts) -> Result<Request, String> {
        let request = Request::read(args, timeouts)?;
        self.allows(&request.host)?;
        Ok(request)
    }

    /// Why `host` may not be reached, if it may not.
    fn allows(&self, host: &str) -> Result<(), String> {
        if self.reach.allows_host(host) {
            Ok(())
        } else {
            Err(format!(
                "`{host}` is not among the hosts this provider may reach: list it in `[http] hosts`, or have a mod grant it"
            ))
        }
    }

    /// Takes one of the provider's places for a request, or says none is
    /// left; the place is given back as the [`Place`] drops.
    fn place(&self) -> Result<Place, String> {
        self.in_flight
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_IN_FLIGHT).then_some(n + 1)
            })
            .map_err(|_| format!("{MAX_IN_FLIGHT} requests are already going"))?;
        Ok(Place(self.in_flight.clone()))
    }

    /// Takes a place for one more running thread, or says too many are
    /// still ending; given back as the thread ends.
    fn runner(&self) -> Result<Place, String> {
        self.running
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_RUNNING).then_some(n + 1)
            })
            .map_err(|_| {
                format!("{MAX_RUNNING} requests cancelled earlier are still ending; try again soon")
            })?;
        Ok(Place(self.running.clone()))
    }

    fn fetch(&mut self, args: &str) -> Result<String, String> {
        let request = self.check(args, request::FETCH)?;
        let place = self.place()?;
        let (done, answer) = mpsc::sync_channel(1);
        let (agent, provider, max) = (
            self.agent.clone(),
            self.reach.provider.clone(),
            self.max_response,
        );
        std::thread::Builder::new()
            .name("provider-http".to_owned())
            .spawn(move || {
                let _place = place;
                let _ = done.send(run(&agent, &provider, request, max));
            })
            .map_err(|error| format!("cannot start a request: {error}"))?;
        loop {
            match answer.recv_timeout(POLL) {
                Ok(answer) => return answer.map(|answer| answer.json().to_string()),
                Err(mpsc::RecvTimeoutError::Timeout) if self.stop.load(Ordering::Relaxed) => {
                    return Err("provider is stopping".to_owned());
                },
                Err(mpsc::RecvTimeoutError::Timeout) => {},
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("the request stopped".to_owned());
                },
            }
        }
    }

    fn send(&mut self, args: &str) -> Result<String, String> {
        let request = self.check(args, request::SEND)?;
        let runner = self.runner()?;
        let place = self.place()?;
        let agent = self.own_agent();
        let reply = self.reply(request.tag.clone(), Some(agent.clone()), None, Some(place));
        let id = reply.id;
        let (provider, max) = (self.reach.provider.clone(), self.max_response);
        std::thread::Builder::new()
            .name("provider-http".to_owned())
            .spawn(move || {
                let _runner = runner;
                let answered = run(&agent, &provider, request, max);
                reply.end(match answered {
                    Ok(answer) => answer.json(),
                    Err(error) => json!({ "error": error }),
                });
            })
            .map_err(|error| format!("cannot start a request: {error}"))?;
        Ok(json!({ "id": id }).to_string())
    }
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// An agent whose every connection goes through `reach`'s guard.
fn agent(reach: &Arc<Reach>) -> Agent {
    let config = Config::builder()
        .http_status_as_error(false)
        .proxy(None)
        .max_redirects(MAX_REDIRECTS)
        .save_redirect_history(false)
        .user_agent(format!("Moonframe provider {}", reach.provider))
        .timeout_resolve(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .max_idle_connections_per_host(2)
        // A response's head, all its headers together, is at most this:
        // a server cannot fill memory with headers, as bodies are capped.
        .max_response_header_size(MAX_HEAD)
        .build();
    Agent::with_parts(config, DefaultConnector::default(), Guard(reach.clone()))
}

/// Makes `request`, up to its response's head.
fn respond(
    agent: &Agent,
    provider: &str,
    request: &Request,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    tracing::debug!(provider, method = %request.method, host = %request.host, "http request");
    let mut builder = ureq::http::Request::builder()
        .method(request.method.as_str())
        .uri(&request.url);
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    let built = builder
        .body(request.body.clone())
        .map_err(|error| format!("the request: {error}"))?;
    let built = agent
        .configure_request(built)
        .timeout_global(Some(request.timeout))
        .build();
    agent.run(built).map_err(|error| problem(&error))
}

/// The status, final address and headers of `response`.
fn head(response: &ureq::http::Response<ureq::Body>) -> (u16, String, Vec<(String, String)>) {
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    (
        response.status().as_u16(),
        ureq::ResponseExt::get_uri(response).to_string(),
        headers,
    )
}

/// Makes `request`, reading at most `max` bytes of the response's body.
fn run(agent: &Agent, provider: &str, request: Request, max: usize) -> Result<Answer, String> {
    let mut response = respond(agent, provider, &request)?;
    let (status, url, headers) = head(&response);
    read_body(&mut response, provider, &request, status, url, headers, max)
}

/// The rest of a response whose head was read.
fn read_body(
    response: &mut ureq::http::Response<ureq::Body>,
    provider: &str,
    request: &Request,
    status: u16,
    url: String,
    headers: Vec<(String, String)>,
    max: usize,
) -> Result<Answer, String> {
    let body = response
        .body_mut()
        .with_config()
        .limit(max as u64)
        .read_to_vec()
        .map_err(|error| problem(&error))?;
    tracing::debug!(provider, status, host = %request.host, "http answered");
    Ok(Answer {
        status,
        url,
        headers,
        body,
    })
}

/// What went wrong, as the provider hears it: the guard's reason as it
/// gave it, else ureq's, without the address (which may hold a token).
fn problem(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Other(inner) => match inner.downcast_ref::<Refused>() {
            Some(Refused(why)) => format!("refused: {why}"),
            None => inner.to_string(),
        },
        ureq::Error::Timeout(_) => "the request timed out".to_owned(),
        ureq::Error::BodyExceedsLimit(most) => {
            format!("the response's body is larger than {most} bytes")
        },
        ureq::Error::TooManyRedirects => {
            format!("more than {MAX_REDIRECTS} redirects")
        },
        ureq::Error::Io(error) => match error.get_ref() {
            Some(inner) => match inner.downcast_ref::<Refused>() {
                Some(Refused(why)) => format!("refused: {why}"),
                None => error.to_string(),
            },
            None => error.to_string(),
        },
        other => other.to_string(),
    }
}

#[cfg(test)]
impl Client {
    pub(super) fn for_test(
        access: crate::HttpAccess,
        names: BTreeMap<String, Vec<std::net::IpAddr>>,
        inbox: mpsc::Sender<Message>,
        max_response: usize,
    ) -> Self {
        let mut client = Self::with_reach(
            Reach {
                provider: "test".to_owned(),
                folder: "/test".into(),
                access,
                grants: crate::HttpGrants::default(),
                public: |ip| ip.is_loopback() || moonframe_core::public_address(ip),
                names,
            },
            inbox,
            Arc::default(),
        );
        client.max_response = max_response;
        client
    }

    /// The same, holding at most `most` bytes of answers for the provider.
    pub(super) fn with_queue(mut self, most: usize) -> Self {
        self.queued = Arc::new(Queued::new(most));
        self
    }

    pub(super) fn grants(&self) -> &crate::HttpGrants {
        &self.reach.grants
    }
}
