//! The engine over the bridge: plain Rust in, plain Rust out.

use {
    crate::{FileInfo, PeerInfo, Settings, Status, TrackerInfo, bridge::ffi},
    cxx::UniquePtr,
};

pub struct Engine {
    session: UniquePtr<ffi::Session>,
}

fn settings(s: &Settings) -> ffi::Settings {
    ffi::Settings {
        listen_interfaces: s.listen_interfaces.clone(),
        outgoing_interfaces: s.outgoing_interfaces.clone(),
        fingerprint: s.fingerprint.clone(),
        user_agent: s.user_agent.clone(),
        dht: s.dht,
        lsd: s.lsd,
        upnp: s.upnp,
        natpmp: s.natpmp,
        download_limit: s.download_limit,
        upload_limit: s.upload_limit,
        state_dir: s.state_dir.clone(),
        proxy_host: s.proxy_host.clone(),
        proxy_port: s.proxy_port,
    }
}

impl Engine {
    pub fn new(s: &Settings) -> Result<Self, String> {
        let session = ffi::new_session(&settings(s)).map_err(|e| e.to_string())?;
        if session.is_null() {
            return Err("libtorrent did not start".to_owned());
        }
        Ok(Self { session })
    }

    pub fn version() -> String {
        ffi::libtorrent_version()
    }

    pub fn apply(&mut self, s: &Settings) {
        if let Some(session) = self.session.as_mut() {
            session.apply(&settings(s));
        }
    }

    pub fn add_magnet(
        &mut self,
        uri: &str,
        save_path: &str,
        paused: bool,
    ) -> Result<String, String> {
        let session = self.session.as_mut().ok_or("no session")?;
        session
            .add_magnet(uri, save_path, paused)
            .map_err(|e| e.to_string())
    }

    pub fn add_torrent(
        &mut self,
        bytes: &[u8],
        save_path: &str,
        paused: bool,
        skip_check: bool,
        sequential: bool,
    ) -> Result<String, String> {
        let session = self.session.as_mut().ok_or("no session")?;
        session
            .add_torrent(bytes, save_path, paused, skip_check, sequential)
            .map_err(|e| e.to_string())
    }

    /// Start a stopped torrent only to check its files: it stops again once
    /// checked, before anything downloads.
    pub fn check_then_stop(&mut self, hash: &str) -> bool {
        self.session
            .as_mut()
            .is_some_and(|s| s.check_then_stop(hash))
    }

    pub fn remove(&mut self, hash: &str, delete_files: bool) -> bool {
        self.session
            .as_mut()
            .is_some_and(|s| s.remove(hash, delete_files))
    }

    pub fn pause(&mut self, hash: &str) -> bool {
        self.session.as_mut().is_some_and(|s| s.pause(hash))
    }

    pub fn resume(&mut self, hash: &str) -> bool {
        self.session.as_mut().is_some_and(|s| s.resume(hash))
    }

    pub fn reannounce(&mut self, hash: &str) -> bool {
        self.session.as_mut().is_some_and(|s| s.reannounce(hash))
    }

    pub fn recheck(&mut self, hash: &str) -> bool {
        self.session.as_mut().is_some_and(|s| s.recheck(hash))
    }

    pub fn set_file_priority(&mut self, hash: &str, index: i32, priority: i32) -> bool {
        self.session
            .as_mut()
            .is_some_and(|s| s.set_file_priority(hash, index, priority))
    }

    pub fn statuses(&self) -> Vec<Status> {
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        session
            .statuses()
            .into_iter()
            .map(|s| Status {
                hash: s.hash,
                name: s.name,
                save_path: s.save_path,
                total_size: s.total_size,
                total_wanted: s.total_wanted,
                total_done: s.total_done,
                progress: s.progress,
                state: s.state,
                paused: s.paused,
                download_rate: s.download_rate,
                upload_rate: s.upload_rate,
                all_time_upload: s.all_time_upload,
                all_time_download: s.all_time_download,
                num_seeds: s.num_seeds,
                num_peers: s.num_peers,
                num_complete: s.num_complete,
                num_incomplete: s.num_incomplete,
                current_tracker: s.current_tracker,
                is_private: s.is_private,
                has_metadata: s.has_metadata,
                added_time: s.added_time,
                completed_time: s.completed_time,
                seeding_seconds: s.seeding_seconds,
                error: s.error,
            })
            .collect()
    }

    pub fn trackers(&self, hash: &str) -> Vec<TrackerInfo> {
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        session
            .trackers(hash)
            .into_iter()
            .map(|t| TrackerInfo {
                url: t.url,
                tier: t.tier,
                working: t.working,
                updating: t.updating,
                contacted: t.contacted,
                message: t.message,
                seeds: t.seeds,
                leeches: t.leeches,
                downloaded: t.downloaded,
                next_announce: t.next_announce,
                fails: t.fails,
            })
            .collect()
    }

    pub fn files(&self, hash: &str) -> Vec<FileInfo> {
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        session
            .files(hash)
            .into_iter()
            .map(|f| FileInfo {
                index: f.index,
                path: f.path,
                size: f.size,
                done: f.done,
                priority: f.priority,
            })
            .collect()
    }

    pub fn peers(&self, hash: &str) -> Vec<PeerInfo> {
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        session
            .peers(hash)
            .into_iter()
            .map(|p| PeerInfo {
                ip: p.ip,
                port: p.port,
                client: p.client,
                progress: p.progress,
                down: p.down,
                up: p.up,
                flags: p.flags,
            })
            .collect()
    }

    /// Handle what libtorrent reported; returns its problems.
    pub fn poll(&mut self) -> Vec<String> {
        self.session.as_mut().map(|s| s.poll()).unwrap_or_default()
    }

    pub fn save_changed(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.save_changed();
        }
    }

    pub fn listen_error(&self) -> String {
        self.session
            .as_ref()
            .map(|s| s.listen_error())
            .unwrap_or_default()
    }

    /// The IPv4 address trackers last said they saw this session at; empty
    /// until one has.
    pub fn external_address(&self) -> String {
        self.session
            .as_ref()
            .map(|s| s.external_address())
            .unwrap_or_default()
    }
}
