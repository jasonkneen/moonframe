//! The `http` capability: a wasm provider's requests to the hosts it may
//! reach (http_access.rs), through `host_call("http", method, args)`.
//!
//! - `fetch` makes the request and answers with the response, holding the
//!   provider until then (20 seconds by default, 30 at most).
//! - `send` answers at once with `{ "id": n }` and makes the request on a
//!   thread of its own: the response comes to the provider's `receive` as
//!   `{ "http": { "id": n, "tag", "status", ... } }`, or with `error`. Its
//!   time runs to 5 minutes, for a long poll (a chat server's events).
//!
//! A provider has at most [`MAX_IN_FLIGHT`] requests going at once. No
//! cookies are kept, no proxy of the system's is used, certificates are
//! always verified (rustls, with Mozilla's roots: webpki-roots), and a redirect
//! drops `Authorization`. Logs name the provider, the method and the host,
//! never a path, a header, or a body.

mod guard;
mod request;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;

use {
    crate::{Data, Message},
    guard::{Guard, Reach, Refused},
    request::{Answer, MAX_RESPONSE, Request, Timeouts},
    std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc,
        },
        time::Duration,
    },
    ureq::{Agent, config::Config, unversioned::transport::DefaultConnector},
};

/// Requests one provider may have going at once.
pub(crate) const MAX_IN_FLIGHT: usize = 8;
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
    next: u64,
    stop: Arc<AtomicBool>,
    max_response: usize,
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
                names: std::collections::BTreeMap::new(),
            },
            inbox,
            stop,
        )
    }

    fn with_reach(reach: Reach, inbox: mpsc::Sender<Message>, stop: Arc<AtomicBool>) -> Self {
        let reach = Arc::new(reach);
        let config = Config::builder()
            .http_status_as_error(false)
            .proxy(None)
            .max_redirects(MAX_REDIRECTS)
            .save_redirect_history(false)
            .user_agent(format!("Moonframe provider {}", reach.provider))
            .timeout_resolve(Some(Duration::from_secs(10)))
            .timeout_connect(Some(Duration::from_secs(10)))
            .max_idle_connections_per_host(2)
            .build();
        let agent = Agent::with_parts(config, DefaultConnector::default(), Guard(reach.clone()));
        Self {
            reach,
            agent,
            inbox,
            in_flight: Arc::default(),
            next: 0,
            stop,
            max_response: MAX_RESPONSE,
        }
    }

    /// `host_call("http", method, args)`.
    pub(crate) fn call(&mut self, method: &str, args: &str) -> Result<String, String> {
        if args.len() > MAX_ARGS {
            return Err(format!("http's arguments exceed {MAX_ARGS} bytes"));
        }
        match method {
            "fetch" => self.fetch(args),
            "send" => self.send(args),
            other => Err(format!(
                "`http` has no method `{other}`; it has `fetch` and `send`"
            )),
        }
    }

    fn check(&self, args: &str, timeouts: Timeouts) -> Result<Request, String> {
        let request = Request::read(args, timeouts)?;
        if !self.reach.allows_host(&request.host) {
            return Err(format!(
                "`{}` is not among the hosts this provider may reach: list it in `[http] hosts`, or have a mod grant it",
                request.host
            ));
        }
        Ok(request)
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
        let place = self.place()?;
        self.next += 1;
        let id = self.next;
        let tag = request.tag.clone();
        let (agent, provider, max) = (
            self.agent.clone(),
            self.reach.provider.clone(),
            self.max_response,
        );
        let (inbox, stop) = (self.inbox.clone(), self.stop.clone());
        std::thread::Builder::new()
            .name("provider-http".to_owned())
            .spawn(move || {
                let answered = run(&agent, &provider, request, max);
                drop(place);
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let mut answer = match answered {
                    Ok(answer) => answer.json(),
                    Err(error) => serde_json::json!({ "error": error }),
                };
                answer["id"] = id.into();
                if let Some(tag) = tag {
                    answer["tag"] = tag.into();
                }
                let data = match crate::from_json(&serde_json::json!({ "http": answer })) {
                    Ok(data) => data,
                    Err(error) => Data::map([(
                        "http".to_owned(),
                        Data::map([
                            ("id".to_owned(), Data::Integer(id as i64)),
                            ("error".to_owned(), Data::from(error.to_string())),
                        ]),
                    )]),
                };
                // The app's own message (no mod's name), as only the host
                // sends these.
                let _ = inbox.send(Message {
                    from: String::new(),
                    data,
                    origin: None,
                });
            })
            .map_err(|error| format!("cannot start a request: {error}"))?;
        Ok(serde_json::json!({ "id": id }).to_string())
    }
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Makes `request`, reading at most `max` bytes of the response's body.
fn run(agent: &Agent, provider: &str, request: Request, max: usize) -> Result<Answer, String> {
    tracing::debug!(provider, method = %request.method, host = %request.host, "http request");
    let mut builder = ureq::http::Request::builder()
        .method(request.method.as_str())
        .uri(&request.url);
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    let built = builder
        .body(request.body)
        .map_err(|error| format!("the request: {error}"))?;
    let built = agent
        .configure_request(built)
        .timeout_global(Some(request.timeout))
        .build();
    let mut response = agent.run(built).map_err(|error| problem(&error))?;
    let status = response.status().as_u16();
    let url = ureq::ResponseExt::get_uri(&response).to_string();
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
        names: std::collections::BTreeMap<String, Vec<std::net::IpAddr>>,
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

    pub(super) fn grants(&self) -> &crate::HttpGrants {
        &self.reach.grants
    }
}
