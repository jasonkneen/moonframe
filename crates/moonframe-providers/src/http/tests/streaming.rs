//! `stream`, `cancel` and websockets against servers on this machine.

use {
    super::*,
    tungstenite::{
        Message as Frame,
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};

/// The `http` part of each message the provider heard, until `done` or an
/// error, or `wait` passes.
fn heard(messages: &mpsc::Receiver<Message>, wait: Duration) -> Vec<Value> {
    let mut got = Vec::new();
    let deadline = Instant::now() + wait;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok(message) = messages.recv_timeout(left) else {
            break;
        };
        let http = crate::to_json(&message.data)["http"].clone();
        let end = http.get("done").is_some() || http.get("error").is_some();
        got.push(http);
        if end {
            break;
        }
    }
    got
}

/// A server that answers with a head and then `body`'s parts, `gap` apart,
/// without a length: it ends as it closes.
fn trickle(status: &'static str, parts: &'static [&'static str], gap: Duration) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(mut client) = client else {
                continue;
            };
            std::thread::spawn(move || {
                read_request(&mut client);
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
                );
                if client.write_all(head.as_bytes()).is_err() {
                    return;
                }
                for part in parts {
                    std::thread::sleep(gap);
                    if client.write_all(part.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

#[test]
fn a_stream_arrives_event_by_event() {
    let port = trickle(
        "200 OK",
        &[
            "event: hello\ndata: one\n\n",
            "data: two\n",
            "data: lines\n\n",
        ],
        Duration::from_millis(30),
    );
    let (mut client, messages) = client(&["api.test"]);
    let args = json!({ "url": format!("http://api.test:{port}/events"), "tag": "events" });
    let id = json(&client.call("stream", &args.to_string()).unwrap())["id"].clone();
    let got = heard(&messages, Duration::from_secs(10));
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!(
        (got[0]["status"].clone(), got[0]["streaming"].clone()),
        (json!(200), json!(true))
    );
    assert_eq!(got[0]["headers"]["content-type"], "text/event-stream");
    assert_eq!(got[1]["data"], "one");
    assert_eq!(got[1]["event"], "hello");
    assert_eq!(got[2]["data"], "two\nlines");
    assert_eq!(got[3]["done"], true);
    assert!(
        got.iter()
            .all(|piece| piece["id"] == id && piece["tag"] == "events")
    );

    let lines = trickle("200 OK", &["{\"a\":1}\n{\"b\":2}\n"], Duration::ZERO);
    let args = json!({ "url": format!("http://api.test:{lines}/"), "format": "lines" });
    client.call("stream", &args.to_string()).unwrap();
    let got = heard(&messages, Duration::from_secs(10));
    assert_eq!(got[1]["data"], "{\"a\":1}");
    assert_eq!(got[2]["data"], "{\"b\":2}");

    let error = client
        .call(
            "send",
            &json!({ "url": "http://api.test/", "format": "lines" }).to_string(),
        )
        .unwrap_err();
    assert!(error.contains("`format` is for `stream`"), "{error}");
}

#[test]
fn a_failed_stream_comes_whole() {
    let (port, _) = server(|_| answer("401 Unauthorized", "", b"{\"error\":\"token\"}"));
    let (mut client, messages) = client(&["api.test"]);
    let args = json!({ "url": format!("http://api.test:{port}/events") });
    client.call("stream", &args.to_string()).unwrap();
    let got = heard(&messages, Duration::from_secs(10));
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        (
            got[0]["status"].clone(),
            got[0]["body"].clone(),
            got[0]["done"].clone()
        ),
        (json!(401), json!("{\"error\":\"token\"}"), json!(true))
    );
}

#[test]
fn a_cancelled_stream_says_nothing_more_and_frees_its_place() {
    let port = trickle(
        "200 OK",
        &["data: first\n\n", "data: second\n\n", "data: third\n\n"],
        Duration::from_millis(700),
    );
    let (mut client, messages) = client(&["api.test"]);
    let args = json!({ "url": format!("http://api.test:{port}/") });
    let id = json(&client.call("stream", &args.to_string()).unwrap())["id"].clone();
    let first = heard(&messages, Duration::from_millis(1000));
    assert!(
        first.iter().any(|piece| piece["data"] == "first"),
        "{first:?}"
    );
    let cancel = json!({ "id": id });
    assert_eq!(
        json(&client.call("cancel", &cancel.to_string()).unwrap()),
        json!({ "cancelled": true })
    );
    assert_eq!(
        json(&client.call("cancel", &cancel.to_string()).unwrap()),
        json!({ "cancelled": false })
    );
    assert!(heard(&messages, Duration::from_secs(1)).is_empty());
    // Its thread ends at the next piece; its place is free again.
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(client.in_flight.load(Ordering::Acquire), 0);
}

/// A websocket server that echoes text, then sends bytes and closes.
#[allow(clippy::result_large_err, reason = "tungstenite's own callback type")]
fn echo() -> (u16, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (heard, said) = mpsc::channel();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else {
                continue;
            };
            let heard = heard.clone();
            std::thread::spawn(move || {
                let callback =
                    |request: &tungstenite::handshake::server::Request,
                     mut response: tungstenite::handshake::server::Response| {
                        let _ = heard.send(format!(
                            "token={}",
                            request
                                .headers()
                                .get("authorization")
                                .and_then(|value| value.to_str().ok())
                                .unwrap_or("")
                        ));
                        response
                            .headers_mut()
                            .insert("sec-websocket-protocol", "chat.v1".parse().unwrap());
                        Ok(response)
                    };
                let Ok(mut socket) = tungstenite::accept_hdr(client, callback) else {
                    return;
                };
                while let Ok(frame) = socket.read() {
                    if let Frame::Text(text) = frame {
                        let _ = heard.send(text.to_string());
                        let _ = socket.send(Frame::text(format!("echo: {text}")));
                        let _ = socket.send(Frame::binary(vec![1, 2, 3]));
                        let _ = socket.close(Some(CloseFrame {
                            code: CloseCode::Normal,
                            reason: "bye".into(),
                        }));
                    }
                }
            });
        }
    });
    (port, said)
}

#[test]
fn a_websocket_carries_messages_both_ways() {
    let (port, said) = echo();
    let (mut client, messages) = client(&["api.test"]);
    let args = json!({
        "url": format!("ws://api.test:{port}/socket"),
        "headers": { "Authorization": "Bearer t0k" },
        "protocols": ["chat.v1"],
        "tag": "live",
    });
    let id = json(&client.call("websocket", &args.to_string()).unwrap())["id"].clone();
    let open = heard(&messages, Duration::from_secs(5));
    assert_eq!(
        (
            open[0]["websocket"].clone(),
            open[0]["protocol"].clone(),
            open[0]["tag"].clone()
        ),
        (json!("open"), json!("chat.v1"), json!("live"))
    );
    assert_eq!(said.recv().unwrap(), "token=Bearer t0k");
    let send = json!({ "id": id, "text": "hi" });
    client.call("ws_send", &send.to_string()).unwrap();
    let got = heard(&messages, Duration::from_secs(5));
    assert_eq!(said.recv().unwrap(), "hi");
    assert_eq!(got[0]["text"], "echo: hi");
    assert_eq!(got[1]["base64"], "AQID");
    assert_eq!(
        (
            got[2]["done"].clone(),
            got[2]["code"].clone(),
            got[2]["reason"].clone()
        ),
        (json!(true), json!(1000), json!("bye"))
    );
    let error = client.call("ws_send", &send.to_string()).unwrap_err();
    assert!(error.contains("no websocket"), "{error}");
}

#[test]
fn a_websocket_is_checked_as_a_request_is() {
    let (mut client, messages) = client(&["api.test", "intranet.test", "plain.test"]);
    for (url, problem) in [
        ("wss://nowhere.test/", "not among the hosts"),
        ("https://api.test/", "wss (or ws)"),
        ("ws://me:pw@api.test/", "user name or password"),
    ] {
        let error = client
            .call("websocket", &json!({ "url": url }).to_string())
            .unwrap_err();
        assert!(error.contains(problem), "{url}: {error}");
    }
    for (url, problem) in [
        ("ws://intranet.test/", "private network"),
        ("ws://plain.test/", "use https"),
    ] {
        client
            .call("websocket", &json!({ "url": url }).to_string())
            .unwrap();
        let got = heard(&messages, Duration::from_secs(5));
        let error = got[0]["error"].as_str().unwrap_or_default();
        assert!(
            error.contains("refused") && error.contains(problem),
            "{url}: {got:?}"
        );
    }
}

#[test]
fn answers_wait_while_the_provider_has_not_taken_enough() {
    let (port, _) = server(|_| answer("200 OK", "", b"hello"));
    let (client, messages) = client(&["api.test"]);
    // Room for one answer at a time.
    let mut client = client.with_queue(1);
    let args = json!({ "url": format!("http://api.test:{port}/") }).to_string();
    for _ in 0..3 {
        client.call("send", &args).unwrap();
    }
    let first = messages.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        messages.recv_timeout(Duration::from_millis(500)).is_err(),
        "the next waits until the first is taken"
    );
    // The two waiting keep their places (the first, handed over, gave its
    // back): no more can pile up behind them.
    for _ in 2..MAX_IN_FLIGHT {
        client.call("send", &args).unwrap();
    }
    std::thread::sleep(Duration::from_millis(300));
    let error = client.call("send", &args).unwrap_err();
    assert!(error.contains("already going"), "{error}");
    client.taken(crate::json::json(&first.data).to_string().len());
    let second = messages.recv_timeout(Duration::from_secs(5)).unwrap();
    client.taken(crate::json::json(&second.data).to_string().len());
    messages.recv_timeout(Duration::from_secs(5)).unwrap();
    // The first's place is free again once it was handed over.
    std::thread::sleep(Duration::from_millis(100));
    client.call("send", &args).unwrap();
}

#[test]
fn grants_count_only_while_a_provider_takes_them() {
    let (port, _) = server(|_| answer("200 OK", "", b"hi"));
    let here: IpAddr = "127.0.0.1".parse().unwrap();
    let access = HttpAccess {
        hosts: Vec::new(),
        grants: Vec::new(),
        local: false,
    };
    let (inbox, _messages) = mpsc::channel();
    let mut client = Client::for_test(
        access,
        [("granted.test".to_owned(), vec![here])].into(),
        inbox,
        MAX_RESPONSE,
    );
    client
        .grants()
        .set("test", Path::new("/test"), "granted.test", true)
        .unwrap();
    let args = json!({ "url": format!("http://granted.test:{port}/") }).to_string();
    let error = client.call("fetch", &args).unwrap_err();
    assert!(error.contains("not among"), "{error}");
}

// Not on Windows: ureq cancels by shutting the socket down, which wakes a
// read blocked on it on Unix but not on Windows, where the stream only ends
// at the server's next piece. Interrupting it there needs a transport that
// polls its reads.
#[cfg(not(windows))]
#[test]
fn cancelling_a_quiet_stream_frees_its_place_at_once() {
    let port = trickle(
        "200 OK",
        &["data: first\n\n", "data: much later\n\n"],
        Duration::from_secs(20),
    );
    let (mut client, messages) = client(&["api.test"]);
    let args = json!({ "url": format!("http://api.test:{port}/") });
    let id = json(&client.call("stream", &args.to_string()).unwrap())["id"].clone();
    // The head arrives; then the server says nothing for a long while.
    let open = heard(&messages, Duration::from_millis(500));
    assert_eq!(open[0]["streaming"], true, "{open:?}");
    assert_eq!(client.in_flight.load(Ordering::Acquire), 1);
    client
        .call("cancel", &json!({ "id": id }).to_string())
        .unwrap();
    // Cut short well before the server's next piece, 20 seconds away;
    // how soon depends on the system's sockets.
    let deadline = Instant::now() + Duration::from_secs(5);
    while client.in_flight.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        client.in_flight.load(Ordering::Acquire),
        0,
        "the read was cut short"
    );
}

#[test]
fn a_websocket_refuses_more_than_it_can_hold_to_send() {
    // A server that opens the websocket, then never reads.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Some(Ok(client)) = listener.incoming().next()
            && let Ok(socket) = tungstenite::accept(client)
        {
            std::thread::sleep(Duration::from_secs(30));
            drop(socket);
        }
    });
    let (mut client, messages) = client(&["api.test"]);
    let id = json(
        &client
            .call(
                "websocket",
                &json!({ "url": format!("ws://api.test:{port}/") }).to_string(),
            )
            .unwrap(),
    )["id"]
        .clone();
    assert_eq!(
        heard(&messages, Duration::from_secs(5))[0]["websocket"],
        "open"
    );
    let big = json!({ "id": id, "text": "x".repeat(1024 * 1024) }).to_string();
    let mut refused = None;
    for sent in 0..64 {
        if let Err(error) = client.call("ws_send", &big) {
            refused = Some((sent, error));
            break;
        }
    }
    let Some((sent, error)) = refused else {
        panic!("ws_send is refused once its budget is full");
    };
    assert!(error.contains("waiting to go out"), "{error}");
    assert!(sent <= 16, "refused after {sent} messages");
}

#[test]
fn a_response_head_too_large_is_an_error() {
    let (port, _) = server(|_| {
        let huge = format!("X-Huge: {}\r\n", "h".repeat(100 * 1024));
        answer("200 OK", &huge, b"ok")
    });
    let (mut client, _) = client(&["api.test"]);
    let args = json!({ "url": format!("http://api.test:{port}/") });
    assert!(client.call("fetch", &args.to_string()).is_err());
}

#[test]
fn threads_still_ending_are_capped_too() {
    let (client, _) = client(&["api.test"]);
    let runners: Vec<Place> = (0..MAX_RUNNING).map(|_| client.runner().unwrap()).collect();
    let error = client.runner().err().unwrap_or_default();
    assert!(error.contains("still ending"), "{error}");
    drop(runners);
    assert!(client.runner().is_ok());
}
