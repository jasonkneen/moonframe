//! Requests to servers on this machine, which the tests' guard counts as
//! public (`Client::for_test`), under names of their own: `api.test` and
//! `other.test` are this machine, `intranet.test` a private address and
//! `plain.test` a public one, neither ever connected to.

use {
    super::*,
    crate::HttpAccess,
    std::{
        io::{Read, Write},
        net::{IpAddr, TcpListener},
        path::Path,
        time::Instant,
    },
};

/// A server on this machine that answers each connection with what
/// `reply` makes of the request it read, and hands each request on.
fn server(
    reply: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
) -> (u16, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (heard, requests) = mpsc::channel();
    let reply = Arc::new(reply);
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(mut client) = client else {
                continue;
            };
            let (heard, reply) = (heard.clone(), reply.clone());
            std::thread::spawn(move || {
                let request = read_request(&mut client);
                let answer = reply(&request);
                let _ = heard.send(request);
                let _ = client.write_all(&answer);
            });
        }
    });
    (port, requests)
}

/// A request's head and its body (by `Content-Length`), as text.
fn read_request(client: &mut std::net::TcpStream) -> String {
    let mut read = Vec::new();
    let mut buffer = [0; 4096];
    while let Ok(n) = client.read(&mut buffer) {
        if n == 0 {
            break;
        }
        read.extend_from_slice(&buffer[..n]);
        let text = String::from_utf8_lossy(&read);
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text[..end]
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if read.len() >= end + 4 + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&read).into_owned()
}

fn answer(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut answer = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    answer.extend_from_slice(body);
    answer
}

fn client(hosts: &[&str]) -> (Client, mpsc::Receiver<Message>) {
    client_with(hosts, MAX_RESPONSE)
}

fn client_with(hosts: &[&str], max_response: usize) -> (Client, mpsc::Receiver<Message>) {
    let here: IpAddr = "127.0.0.1".parse().unwrap();
    let names = [
        ("api.test", here),
        ("other.test", here),
        ("granted.test", here),
        ("intranet.test", "10.1.2.3".parse().unwrap()),
        ("plain.test", "93.184.216.34".parse().unwrap()),
    ]
    .into_iter()
    .map(|(name, ip)| (name.to_owned(), vec![ip]))
    .collect();
    let access = HttpAccess {
        hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        grants: vec!["signin".to_owned()],
        local: false,
    };
    let (inbox, messages) = mpsc::channel();
    (
        Client::for_test(access, names, inbox, max_response),
        messages,
    )
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn an_allowed_host_is_reached_with_the_request_as_asked() {
    let (port, requests) = server(|_| {
        answer(
            "201 Created",
            "Content-Type: text/plain\r\nX-Twice: a\r\nX-Twice: b\r\n",
            b"made",
        )
    });
    let (mut client, _) = client(&["api.test"]);
    let args = serde_json::json!({
        "method": "post",
        "url": format!("http://api.test:{port}/v1/things?x=1"),
        "headers": { "Authorization": "Bearer secret", "Content-Type": "application/json" },
        "body": "{\"name\":\"a\"}",
    });
    let got = json(&client.call("fetch", &args.to_string()).unwrap());
    assert_eq!(got["status"], 201);
    assert_eq!(got["body"], "made");
    assert_eq!(got["headers"]["content-type"], "text/plain");
    assert_eq!(got["headers"]["x-twice"], "a, b");
    assert_eq!(got["url"], format!("http://api.test:{port}/v1/things?x=1"));
    let request = requests.recv().unwrap();
    assert!(
        request.starts_with("POST /v1/things?x=1 HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(
        request.contains("authorization: Bearer secret")
            || request.contains("Authorization: Bearer secret"),
        "{request}"
    );
    assert!(request.ends_with("{\"name\":\"a\"}"), "{request}");
    assert!(
        !request.to_ascii_lowercase().contains("cookie"),
        "{request}"
    );
}

#[test]
fn a_host_off_the_list_or_off_the_internet_is_refused_before_connecting() {
    let (mut client, _) = client(&["api.test", "intranet.test", "plain.test"]);
    for (url, problem) in [
        ("https://nowhere.test/", "not among the hosts"),
        ("http://intranet.test/admin", "private network"),
        ("https://intranet.test/admin", "private network"),
        ("http://plain.test/", "use https"),
        ("https://me:pw@api.test/", "user name or password"),
        ("file:///etc/passwd", "https (or http) address"),
    ] {
        let args = serde_json::json!({ "url": url });
        let error = client.call("fetch", &args.to_string()).unwrap_err();
        assert!(error.contains(problem), "{url}: {error}");
    }
    for (args, problem) in [
        (
            serde_json::json!({ "url": "https://api.test/", "headers": { "Host": "intranet.test" } }),
            "host's to set",
        ),
        (
            serde_json::json!({ "url": "https://api.test/", "headers": { "X-A": "1\r\nHost: x" } }),
            "line break",
        ),
        (
            serde_json::json!({ "url": "https://api.test/", "method": "CONNECT" }),
            "`method`",
        ),
        (
            serde_json::json!({ "url": "https://api.test/", "body": "a", "body_base64": "YQ==" }),
            "not both",
        ),
        (
            serde_json::json!({ "url": "https://api.test/", "timeout": 120 }),
            "`timeout` is 1 to 30",
        ),
    ] {
        let error = client.call("fetch", &args.to_string()).unwrap_err();
        assert!(error.contains(problem), "{args}: {error}");
    }
    assert!(
        client
            .call("delete", "{}")
            .unwrap_err()
            .contains("`fetch` and `send`")
    );
}

#[test]
fn a_redirect_is_checked_as_the_first_request_was() {
    let (other, requests) = server(|_| answer("200 OK", "", b"landed"));
    let (port, _) = server(move |request| {
        let to = if request.contains("/private") {
            "http://intranet.test/".to_owned()
        } else if request.contains("/unlisted") {
            "http://nowhere.test/".to_owned()
        } else {
            format!("http://other.test:{other}/landing")
        };
        answer("302 Found", &format!("Location: {to}\r\n"), b"")
    });
    let (mut client, _) = client(&["api.test", "other.test", "intranet.test"]);
    let fetch = |client: &mut Client, path: &str| {
        let args = serde_json::json!({
            "url": format!("http://api.test:{port}{path}"),
            "headers": { "Authorization": "Bearer secret" },
        });
        client.call("fetch", &args.to_string())
    };
    let error = fetch(&mut client, "/private").unwrap_err();
    assert!(
        error.contains("refused") && error.contains("private network"),
        "{error}"
    );
    let error = fetch(&mut client, "/unlisted").unwrap_err();
    assert!(error.contains("not among the hosts"), "{error}");
    let got = json(&fetch(&mut client, "/fine").unwrap());
    assert_eq!(got["body"], "landed");
    assert_eq!(got["url"], format!("http://other.test:{other}/landing"));
    let request = requests.recv().unwrap();
    assert!(
        !request.to_ascii_lowercase().contains("authorization"),
        "a redirect drops Authorization: {request}"
    );
}

#[test]
fn a_response_too_large_or_too_slow_is_an_error() {
    let (large, _) = server(|_| answer("200 OK", "", &[b'x'; 4096]));
    let (mut client, _) = client_with(&["api.test"], 1024);
    let args = serde_json::json!({ "url": format!("http://api.test:{large}/") });
    let error = client.call("fetch", &args.to_string()).unwrap_err();
    assert!(error.contains("larger than 1024 bytes"), "{error}");

    let (slow, _) = server(|_| {
        std::thread::sleep(Duration::from_secs(10));
        answer("200 OK", "", b"late")
    });
    let args = serde_json::json!({ "url": format!("http://api.test:{slow}/"), "timeout": 1 });
    let started = Instant::now();
    let error = client.call("fetch", &args.to_string()).unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_body_that_is_not_text_comes_back_as_base64() {
    let (port, requests) = server(|_| answer("200 OK", "", &[0xff, 0xfe, 0]));
    let (mut client, _) = client(&["api.test"]);
    let args = serde_json::json!({
        "method": "PUT",
        "url": format!("http://api.test:{port}/blob"),
        "body_base64": "AAEC",
    });
    let got = json(&client.call("fetch", &args.to_string()).unwrap());
    assert_eq!(got["body_base64"], "//4A");
    assert!(got.get("body").is_none());
    assert!(requests.recv().unwrap().ends_with("\0\u{1}\u{2}"));
}

#[test]
fn send_answers_at_once_and_the_response_comes_as_a_message() {
    let (port, _) = server(|_| answer("200 OK", "", b"{\"events\":[]}"));
    let (mut client, messages) = client(&["api.test"]);
    let args =
        serde_json::json!({ "url": format!("http://api.test:{port}/events"), "tag": "events" });
    let first = json(&client.call("send", &args.to_string()).unwrap());
    let second = json(&client.call("send", &args.to_string()).unwrap());
    assert_ne!(first["id"], second["id"]);
    let mut ids = Vec::new();
    for _ in 0..2 {
        let message = messages.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(message.from.is_empty(), "the host's own message");
        let data = crate::to_json(&message.data);
        assert_eq!(data["http"]["status"], 200);
        assert_eq!(data["http"]["tag"], "events");
        assert_eq!(data["http"]["body"], "{\"events\":[]}");
        ids.push(data["http"]["id"].clone());
    }
    ids.sort_by_key(|id| id.as_u64());
    assert_eq!(ids, [first["id"].clone(), second["id"].clone()]);

    // A refusal comes back the same way.
    let refused = serde_json::json!({ "url": "https://nowhere.test/" });
    assert!(client.call("send", &refused.to_string()).is_err());
}

#[test]
fn a_provider_has_only_so_many_requests_going() {
    let (port, _) = server(|_| {
        std::thread::sleep(Duration::from_secs(3));
        answer("200 OK", "", b"")
    });
    let (mut client, messages) = client(&["api.test"]);
    let args = serde_json::json!({ "url": format!("http://api.test:{port}/poll") }).to_string();
    for _ in 0..MAX_IN_FLIGHT {
        client.call("send", &args).unwrap();
    }
    let error = client.call("send", &args).unwrap_err();
    assert!(error.contains("already going"), "{error}");
    assert!(
        client
            .call("fetch", &args)
            .unwrap_err()
            .contains("already going")
    );
    // Once one answers, its place is free again.
    messages.recv_timeout(Duration::from_secs(10)).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    client.call("send", &args).unwrap();
}

#[test]
fn a_granted_host_is_reached_from_the_next_request_on() {
    let (port, _) = server(|_| answer("200 OK", "", b"hi"));
    let (mut client, _) = client(&[]);
    let args = serde_json::json!({ "url": format!("http://granted.test:{port}/") }).to_string();
    assert!(
        client
            .call("fetch", &args)
            .unwrap_err()
            .contains("not among")
    );
    client
        .grants()
        .set("test", Path::new("/test"), "granted.test", true)
        .unwrap();
    assert_eq!(json(&client.call("fetch", &args).unwrap())["body"], "hi");
    client
        .grants()
        .set("test", Path::new("/test"), "granted.test", false)
        .unwrap();
    assert!(
        client
            .call("fetch", &args)
            .unwrap_err()
            .contains("not among")
    );
}

#[test]
fn this_machine_and_its_network_need_local() {
    let reach = |local| Reach {
        provider: "p".to_owned(),
        folder: "/p".into(),
        access: HttpAccess {
            hosts: vec!["nas.home".to_owned()],
            grants: Vec::new(),
            local,
        },
        grants: crate::HttpGrants::default(),
        public: moonframe_core::public_address,
        names: std::collections::BTreeMap::new(),
    };
    for ip in [
        "127.0.0.1",
        "10.0.0.2",
        "192.168.1.5",
        "169.254.169.254",
        "::1",
        "fd00::1",
    ] {
        let ip: IpAddr = ip.parse().unwrap();
        assert!(
            reach(false).refuses_address("nas.home", ip, true).is_some(),
            "{ip}"
        );
        assert!(
            reach(true).refuses_address("nas.home", ip, true).is_none(),
            "{ip}"
        );
        assert!(
            reach(true).refuses_address("nas.home", ip, false).is_none(),
            "{ip}: plain http"
        );
    }
    let public: IpAddr = "93.184.216.34".parse().unwrap();
    assert!(
        reach(false)
            .refuses_address("nas.home", public, true)
            .is_none()
    );
    assert!(
        reach(true)
            .refuses_address("nas.home", public, false)
            .is_some(),
        "plain http"
    );
}
