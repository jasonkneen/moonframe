//! Playing from a Jellyfin server: the stream's address (direct play, as
//! the engine decodes everything), and the reports that keep the server's
//! resume points and watched marks right. The library signed in and kept
//! the server (`servers.json` in the state folder) and its token (the
//! keychain); the engine reads both, so no token passes through the app.

use {
    serde_json::{Value, json},
    std::{
        path::PathBuf,
        process::Command,
        thread,
        time::{Duration, Instant},
    },
};

const SERVICE: &str = "moonframe-matinee";
/// Jellyfin counts time in ticks of 100 ns.
const TICKS: f64 = 10_000_000.;
/// How often progress goes to the server while playing.
const EVERY: Duration = Duration::from_secs(10);

/// A server item playing, and what was last told about it.
pub struct Session {
    address: String,
    token: String,
    device: String,
    item: String,
    reported: Option<Instant>,
    paused: bool,
}

fn state_folder() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir)
        .join("moonframe/matinee")
}

/// The address, user and device kept for `server`, and its token.
fn signed_in(server: &str) -> Result<(String, String, String, String), String> {
    let text = std::fs::read_to_string(state_folder().join("servers.json"))
        .map_err(|_| "no Jellyfin server signed in".to_owned())?;
    let kept: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let entry = kept["servers"]
        .as_array()
        .and_then(|servers| servers.iter().find(|entry| entry["id"] == server))
        .ok_or("that server is not signed in")?;
    let address = entry["address"]
        .as_str()
        .ok_or("that server has no address")?
        .trim_end_matches('/')
        .to_owned();
    let user = entry["user_id"].as_str().unwrap_or_default().to_owned();
    let device = kept["device"].as_str().unwrap_or("matinee").to_owned();
    let token = token(server).ok_or("sign in to the server again")?;
    Ok((address, user, device, token))
}

/// The episode of `series` to watch next, as a `play` for it: what a
/// show's page opens ahead.
pub fn next_episode(server: &str, series: &str) -> Result<Option<Value>, String> {
    let (address, user, device, token) = signed_in(server)?;
    let answer: Value = ureq::get(&format!("{address}/Shows/NextUp"))
        .query("seriesId", series)
        .query("userId", &user)
        .query("limit", "1")
        .query("fields", "UserData")
        .header("Authorization", &authorization(&device, &token))
        .call()
        .map_err(|error| error.to_string())?
        .body_mut()
        .read_to_string()
        .map_err(|error| error.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))?;
    Ok(answer["Items"].get(0).map(|item| {
        let ticks = item["UserData"]["PlaybackPositionTicks"]
            .as_f64()
            .unwrap_or(0.);
        json!({
            "server": server,
            "item": item["Id"],
            "start": ticks / TICKS,
            "title": item["SeriesName"],
        })
    }))
}

/// The header Jellyfin signs a request in with: the token goes there, not
/// in the address (shown) nor in `X-Emby-Token` (refused by newer servers).
fn authorization(device: &str, token: &str) -> String {
    format!(
        "MediaBrowser Client=\"Matinee\", Device=\"Mac\", DeviceId=\"{device}\", Version=\"0.1\", Token=\"{token}\""
    )
}

fn token(server: &str) -> Option<String> {
    let found = Command::new("security")
        .args(["find-generic-password", "-s", SERVICE, "-a", server, "-w"])
        .output()
        .ok()?;
    let token = String::from_utf8(found.stdout).ok()?.trim().to_owned();
    (found.status.success() && !token.is_empty()).then_some(token)
}

impl Session {
    /// For `item` on the server `server` (its id): the stream's address,
    /// the header that carries the token (never the address, which is
    /// shown), and the session that reports on it.
    pub fn open(server: &str, item: &str) -> Result<(String, String, Self), String> {
        let (address, _, device, token) = signed_in(server)?;
        let url = format!("{address}/Videos/{item}/stream?static=true");
        let headers = format!("Authorization: {}\r\n", authorization(&device, &token));
        Ok((url, headers, Self {
            address,
            token,
            device,
            item: item.to_owned(),
            reported: None,
            paused: false,
        }))
    }

    fn post(&self, path: &str, body: Value) {
        let url = format!("{}{path}", self.address);
        let authorization = authorization(&self.device, &self.token);
        // Off the engine's loop: a slow server must not hold up playing.
        thread::spawn(move || {
            let sent = ureq::post(&url)
                .header("Authorization", &authorization)
                .header("Content-Type", "application/json")
                .send(body.to_string());
            if let Err(error) = sent {
                eprintln!("jellyfin report: {error}");
            }
        });
    }

    fn body(&self, position: f64, paused: bool) -> Value {
        json!({
            "ItemId": self.item,
            "PositionTicks": (position * TICKS) as i64,
            "IsPaused": paused,
            "CanSeek": true,
            "PlayMethod": "DirectPlay",
        })
    }

    /// Says where playback is: that it started, then every ten seconds and
    /// whenever it pauses or resumes.
    pub fn progress(&mut self, position: f64, paused: bool) {
        let path = match self.reported {
            // Opened ahead and not played yet: the server hears nothing.
            None if paused => return,
            None => "/Sessions/Playing",
            Some(at) if at.elapsed() >= EVERY || paused != self.paused => {
                "/Sessions/Playing/Progress"
            },
            Some(_) => return,
        };
        self.post(path, self.body(position, paused));
        self.reported = Some(Instant::now());
        self.paused = paused;
    }

    /// Says it stopped at `position`: the server keeps it as the resume
    /// point, or marks the item watched near its end.
    pub fn stopped(&self, position: f64) {
        if self.reported.is_some() {
            self.post("/Sessions/Playing/Stopped", self.body(position, false));
        }
    }
}
