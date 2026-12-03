//! `stream`: a request whose body keeps coming, handed to the provider a
//! piece at a time as it arrives: server-sent events (`format = "sse"`,
//! the default) or lines (`"lines"`, as newline-delimited JSON is).
//!
//! The provider hears, each as `{ http = { id, tag, ... } }`:
//! - `{ status, url, headers, streaming = true }` once the head arrives;
//! - `{ data, event?, event_id? }` for each event, or `{ data }` per line;
//! - `{ done = true }` when the server ends it, or `{ error }`.
//!
//! A response that is not a success (2xx) comes whole instead, as `send`'s
//! does, with `done = true`. A piece is at most 1 MiB.

use {
    super::{Client, head, read_body, request::Format, respond},
    serde_json::{Value, json},
    std::io::{BufRead, BufReader, Read as _},
};

/// Largest piece: a line, or an event's data.
pub(super) const MAX_PIECE: usize = 1024 * 1024;

impl Client {
    pub(super) fn stream(&mut self, args: &str) -> Result<String, String> {
        let request = self.check(args, super::request::STREAM)?;
        let format = request.format.unwrap_or(Format::Sse);
        let runner = self.runner()?;
        let place = self.place()?;
        let agent = self.own_agent();
        let reply = self.reply(request.tag.clone(), Some(agent.clone()), None, Some(place));
        let id = reply.id;
        let (provider, max) = (self.reach.provider.clone(), self.max_response);
        std::thread::Builder::new()
            .name("provider-http-stream".to_owned())
            .spawn(move || {
                let _runner = runner;
                let ended = (|| {
                    let mut response = respond(&agent, &provider, &request)?;
                    let (status, url, headers) = head(&response);
                    if !(200..300).contains(&status) {
                        let mut answer = read_body(
                            &mut response,
                            &provider,
                            &request,
                            status,
                            url,
                            headers,
                            max,
                        )?
                        .json();
                        answer["done"] = true.into();
                        reply.end(answer);
                        return Ok(false);
                    }
                    let mut open = super::Answer {
                        status,
                        url,
                        headers,
                        body: Vec::new(),
                    }
                    .json();
                    if let Some(open) = open.as_object_mut() {
                        open.remove("body");
                        open.insert("streaming".to_owned(), true.into());
                    }
                    if !reply.send(open) {
                        return Ok(false);
                    }
                    let reader = BufReader::new(response.into_body().into_reader());
                    pieces(reader, format, MAX_PIECE, |piece| reply.send(piece))?;
                    Ok::<_, String>(true)
                })();
                match ended {
                    Ok(true) => {
                        reply.end(json!({ "done": true }));
                    },
                    Ok(false) => {},
                    Err(error) => {
                        reply.end(json!({ "error": error }));
                    },
                }
            })
            .map_err(|error| format!("cannot start a request: {error}"))?;
        Ok(json!({ "id": id }).to_string())
    }
}

/// Hands `deliver` each piece `reader` holds, as `format` splits it, until
/// it ends or `deliver` answers false. A piece longer than `most` bytes is
/// an error.
pub(super) fn pieces(
    mut reader: impl BufRead,
    format: Format,
    most: usize,
    mut deliver: impl FnMut(Value) -> bool,
) -> Result<(), String> {
    let mut line = Vec::new();
    let (mut event, mut data, mut last_id): (Option<String>, Option<String>, Option<String>) =
        (None, None, None);
    loop {
        line.clear();
        let read = reader
            .by_ref()
            .take(most as u64 + 2)
            .read_until(b'\n', &mut line)
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::TimedOut => "the stream timed out".to_owned(),
                _ => format!("the stream broke: {error}"),
            })?;
        if read == 0 {
            // An event the server never ended with a blank line is dropped,
            // as browsers drop it.
            return Ok(());
        }
        if !line.ends_with(b"\n") && line.len() > most {
            return Err(format!("a line is longer than {most} bytes"));
        }
        while line
            .last()
            .is_some_and(|byte| matches!(byte, b'\n' | b'\r'))
        {
            line.pop();
        }
        let text = String::from_utf8_lossy(&line);
        match format {
            Format::Lines => {
                if !text.is_empty() && !deliver(json!({ "data": text })) {
                    return Ok(());
                }
            },
            Format::Sse if text.is_empty() => {
                if let Some(data) = data.take() {
                    let mut piece = json!({ "data": data });
                    if let Some(event) = event.take() {
                        piece["event"] = event.into();
                    }
                    if let Some(id) = &last_id {
                        piece["event_id"] = id.clone().into();
                    }
                    if !deliver(piece) {
                        return Ok(());
                    }
                }
                event = None;
            },
            Format::Sse if text.starts_with(':') => {},
            Format::Sse => {
                let (field, value) = text.split_once(':').unwrap_or((&text, ""));
                let value = value.strip_prefix(' ').unwrap_or(value);
                match field {
                    "event" => event = Some(value.to_owned()),
                    "data" => {
                        let joined = match data.take() {
                            Some(mut had) => {
                                had.push('\n');
                                had.push_str(value);
                                had
                            },
                            None => value.to_owned(),
                        };
                        if joined.len() > most {
                            return Err(format!("an event is longer than {most} bytes"));
                        }
                        data = Some(joined);
                    },
                    "id" if !value.contains('\0') => last_id = Some(value.to_owned()),
                    _ => {},
                }
            },
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn split(body: &str, format: Format, most: usize) -> (Vec<Value>, Result<(), String>) {
        let mut got = Vec::new();
        let ended = pieces(body.as_bytes(), format, most, |piece| {
            got.push(piece);
            true
        });
        (got, ended)
    }

    #[test]
    fn server_sent_events_arrive_one_by_one() {
        let body = ": a comment\r\nevent: message\r\ndata: {\"a\":1}\r\nid: 7\r\n\r\ndata: one\ndata:two\n\nretry: 10\n\ndata: dropped at the end";
        let (got, ended) = split(body, Format::Sse, MAX_PIECE);
        assert_eq!(ended, Ok(()));
        assert_eq!(got, [
            json!({ "data": "{\"a\":1}", "event": "message", "event_id": "7" }),
            json!({ "data": "one\ntwo", "event_id": "7" }),
        ]);
    }

    #[test]
    fn lines_arrive_one_by_one_and_a_long_one_is_an_error() {
        let (got, ended) = split(
            "{\"a\":1}\n\n{\"b\":2}\r\n{\"c\":3}",
            Format::Lines,
            MAX_PIECE,
        );
        assert_eq!(ended, Ok(()));
        assert_eq!(got, [
            json!({ "data": "{\"a\":1}" }),
            json!({ "data": "{\"b\":2}" }),
            json!({ "data": "{\"c\":3}" }),
        ]);
        let (_, ended) = split(&format!("{}\n", "x".repeat(40)), Format::Lines, 16);
        assert!(ended.unwrap_err().contains("longer than 16"));
        let (_, ended) = split(&"data: x\n".repeat(10), Format::Sse, 16);
        assert!(ended.unwrap_err().contains("event is longer"));
    }

    #[test]
    fn delivery_stops_when_nothing_more_is_wanted() {
        let mut got = 0;
        let ended = pieces("a\nb\nc\n".as_bytes(), Format::Lines, 64, |_| {
            got += 1;
            got < 2
        });
        assert_eq!((ended, got), (Ok(()), 2));
    }
}
